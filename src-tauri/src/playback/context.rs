// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! Playback context: the queue, shuffle/repeat, and track selection.
//!
//! Before this module existed, the play queue and every next/previous/select
//! decision lived in the webview's Pinia store. That made playback depend on the
//! webview staying alive: a backgrounded Android webview stops its timers, so the
//! native MediaSession could queue a command the webview never polled, and
//! `audio:ended` auto-advance (which the webview handled) froze.
//!
//! The context now owns all of that on the Rust side. The engine worker keeps
//! decoding the single loaded track; this context decides *which* track the
//! worker should load, and drives the engine directly. The webview is reduced to
//! a mirror: it sends intent commands and renders the `playback:changed` event.

use std::sync::Mutex;
// `Duration` is only needed by the Android media-control poller below.
#[cfg(target_os = "android")]
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::playback::engine::{AudioState, Command, CrossfadeState, Engine, FadeShape};

/// Separator between a source id and a track path inside a track key.
pub const KEY_SEPARATOR: &str = "::";

/// A track the context can hand straight to the engine: its source plus the
/// in-source path. This is the minimal identity `audio_load` needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub source_id: String,
    pub path: String,
}

/// One transition handed to the context for scheduling.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackTransition {
    /// `sourceId::path` of the outgoing track.
    pub from: String,
    /// `sourceId::path` of the incoming track.
    pub to: String,
    /// Absolute seconds in the outgoing track where the fade starts.
    pub out_at: f64,
    /// Absolute seconds in the incoming track to drop the playhead at, so the
    /// new track enters on its musical Mix In point.
    #[serde(default)]
    pub in_at: f64,
    /// Fade length in seconds.
    pub blend_secs: f64,
    /// Playback-rate multiplier for the incoming deck (beat matching).
    #[serde(default = "unity")]
    pub tempo_ratio: f32,
    /// Linear gain for the incoming deck during the overlap (loudness match).
    #[serde(default = "unity")]
    pub in_gain: f32,
    /// Normalised handoff point inside the overlap.
    #[serde(default = "half")]
    pub handoff: f32,
    /// `crossfade`, `beatMix` or `filterCut`.
    #[serde(default = "default_technique")]
    pub technique: String,
    /// Seconds after handover over which the beat match is ramped back.
    #[serde(default)]
    pub tempo_ramp_secs: f32,
}

fn unity() -> f32 {
    1.0
}

fn half() -> f32 {
    0.5
}

fn default_technique() -> String {
    "crossfade".to_string()
}

/// How long before the Mix Out point the incoming deck is opened and prefilled.
const CROSSFADE_PREPARE_LEAD_SECS: f64 = 8.0;
/// Ceiling for the preparation lead. A long blend is prepared further ahead,
/// but holding a decoded remote stream open for longer than this buys nothing:
/// the incoming ring only keeps a couple of seconds of audio anyway.
const CROSSFADE_MAX_PREPARE_LEAD_SECS: f64 = 20.0;
const MIN_LEAD: f64 = 0.4;

/// How far ahead the incoming deck should be opened for a blend of this length.
///
/// Longer blends need their second deck ready earlier, so the lead grows with
/// the plan instead of staying at the old fixed eight seconds. This is what
/// increases the chance of a real overlap for a slow remote source.
fn prepare_lead(blend_secs: f64) -> f64 {
    (blend_secs.max(0.0) + CROSSFADE_PREPARE_LEAD_SECS)
        .clamp(CROSSFADE_PREPARE_LEAD_SECS, CROSSFADE_MAX_PREPARE_LEAD_SECS)
}

/// A missed cue never fades out the only audible deck. A late, unmodified
/// incoming stream can still enter from zero before the outgoing EOF.
fn start_window(
    plan: &PlaybackTransition,
    position: f64,
    duration: f64,
) -> Option<(f64, f64, FadeShape)> {
    let late = position - plan.out_at;
    let shape = match plan.technique.as_str() {
        "natural" => FadeShape::Natural,
        "filterCut" => FadeShape::Filter,
        _ => FadeShape::Beat,
    };
    if duration > 0.0 && duration - position < 0.75 {
        return None;
    }
    if late <= 0.12 && shape != FadeShape::Natural {
        return Some((plan.out_at, plan.blend_secs, shape));
    }
    let left = if duration > position {
        duration - position
    } else {
        plan.blend_secs - late
    };
    if plan.in_at != 0.0 || (plan.tempo_ratio - 1.0).abs() > 0.0001 || left < 0.75 {
        return None;
    }
    Some((position, left.min(plan.blend_secs), FadeShape::Natural))
}

enum FadePhase {
    Idle,
    Preparing {
        plan: PlaybackTransition,
        token: u64,
    },
    Crossfading {
        plan: PlaybackTransition,
    },
    Skipped {
        from: String,
        to: String,
    },
}

impl Default for FadePhase {
    fn default() -> Self {
        FadePhase::Idle
    }
}

#[derive(Default)]
struct TransitionRuntime {
    plans: Vec<PlaybackTransition>,
    phase: FadePhase,
    /// Monotonic token so a late preparation result cannot start a stale fade.
    crossfade_token: u64,
    /// Last status pushed to the UI, so unchanged ticks stay silent.
    last_status: Option<TransitionStatus>,
}

fn track_key(item: &QueueItem) -> String {
    format!("{}{}{}", item.source_id, KEY_SEPARATOR, item.path)
}

/// Repeat modes, mirroring the frontend's `RepeatMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl Default for RepeatMode {
    fn default() -> Self {
        RepeatMode::Off
    }
}

impl RepeatMode {
    fn cycle(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

/// Serializable snapshot pushed to the webview on every change.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSnapshot {
    pub playlist_id: Option<String>,
    pub queue_id: u64,
    pub previewing: bool,
    pub before_sort: Option<Vec<String>>,
    /// Track keys (`sourceId::path`) of the active, possibly-shuffled queue.
    pub queue: Vec<String>,
    /// Index of the current item within `queue`, or -1 when nothing is queued.
    pub queue_index: i64,
    /// Shuffle on/off.
    pub shuffle: bool,
    /// Repeat mode.
    pub repeat: RepeatMode,
    /// Whether `current` resolved to a real item.
    pub has_track: bool,
    /// Source id of the current item (for the UI's metadata lookup), or null.
    pub current_source_id: Option<String>,
    /// Path of the current item, or null.
    pub current_path: Option<String>,
    /// Whether the engine is currently playing.
    pub is_playing: bool,
    /// When true the queue is pinned to the analysed smart-transition order:
    /// shuffle is ignored and the order never reshuffles.
    pub order_locked: bool,
}

/// Live crossfade state pushed on `playback:transition`.
///
/// Kept separate from [`ContextSnapshot`]: the queue does not change during a
/// fade, and this payload is emitted at the fast tick rate so the UI can drive
/// a progress animation. `active` is only true for a real smart transition
/// (`preparing` while the second deck opens, `crossfading` while both play);
/// skipped transitions are not advertised as active.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionStatus {
    pub active: bool,
    /// `idle`, `preparing` or `crossfading`.
    pub phase: &'static str,
    /// Envelope progress, `0..=1`. Zero while preparing.
    pub progress: f32,
    /// Track key of the outgoing deck.
    pub from: String,
    /// Track key of the incoming deck.
    pub to: String,
    /// Fade length in seconds.
    pub blend_secs: f32,
    /// Seconds until the fade starts; zero once it is running.
    pub starts_in: f32,
    pub seconds_left: f32,
}

impl TransitionStatus {
    fn inactive() -> Self {
        Self {
            active: false,
            phase: "idle",
            progress: 0.0,
            from: String::new(),
            to: String::new(),
            blend_secs: 0.0,
            starts_in: 0.0,
            seconds_left: 0.0,
        }
    }
}

/// The mutable playback context, guarded by a single mutex. All intent commands
/// take the lock, mutate, then emit. The engine is driven synchronously so a
/// `next` that lands a playable track always loads it before the caller returns.
pub struct PlaybackContext {
    engine: Engine,
    /// Used to resolve sources and the manual cache when filtering a
    /// cached-only queue; the context may outlive the webview that set it.
    app: AppHandle,
    inner: Mutex<Inner>,
    /// Smart-transition plans and the fade envelope currently in flight.
    transition: Mutex<TransitionRuntime>,
}

#[derive(Default)]
struct Inner {
    playlist_id: Option<String>,
    queue_id: u64,
    before_sort: Option<Vec<QueueItem>>,
    preview: Option<Box<Preview>>,
    /// Active, possibly-shuffled play order.
    queue: Vec<QueueItem>,
    /// Unshuffled source order, so toggling shuffle off restores it.
    base_queue: Vec<QueueItem>,
    /// Position within `queue`.
    index: i64,
    shuffle: bool,
    repeat: RepeatMode,
    /// Whether the engine should be playing once a track is loaded.
    playing: bool,
    /// When true the queue was narrowed to cached/local tracks because the
    /// user declined cloud playback on a metered connection.
    cached_only: bool,
    /// Bumped when the same item is reselected, to force an engine restart.
    nonce: u64,
    /// Only an explicit smart sort locks shuffle.
    order_locked: bool,
}

struct Preview {
    previous: Inner,
    position: f64,
    plans: Vec<PlaybackTransition>,
    started: std::time::Instant,
    finish: f64,
}

impl Inner {
    fn set_order(&mut self, order: Option<&[String]>) {
        if self.order_locked == order.is_some() {
            return;
        }
        let index = self.index.max(0) as usize;
        let current = self.queue.get(index).cloned();
        if let Some(keys) = order {
            self.before_sort = Some(self.queue.clone());
            let rank: std::collections::HashMap<_, _> = keys
                .iter()
                .enumerate()
                .map(|(i, k)| (k.as_str(), i))
                .collect();
            // History and the audible track are immutable during a live sort.
            if let Some(rest) = self.queue.get_mut(index + 1..) {
                rest.sort_by_cached_key(|item| {
                    rank.get(track_key(item).as_str())
                        .copied()
                        .unwrap_or(usize::MAX)
                });
            }
        } else if let Some(previous) = self.before_sort.take() {
            self.queue = previous;
            self.index = current
                .and_then(|item| self.queue.iter().position(|q| q == &item))
                .map_or(0, |i| i as i64);
        }
        self.order_locked = order.is_some();
    }
}

impl PlaybackContext {
    pub fn new(engine: Engine, app: AppHandle) -> Self {
        Self {
            engine,
            app,
            inner: Mutex::new(Inner::default()),
            transition: Mutex::new(TransitionRuntime::default()),
        }
    }

    /// Whether a track can play without fetching bytes over the network: it is
    /// either in a local source or fully downloaded into the manual cache.
    /// Local source ids and the manual cache are resolved once per queue so a
    /// large library does not re-read the settings store per track.
    fn cached_items(&self, items: Vec<QueueItem>) -> Vec<QueueItem> {
        let local: std::collections::HashSet<String> =
            crate::data::sources::load_sources(&self.app)
                .into_iter()
                .filter(|source| source.is_local())
                .map(|source| source.id)
                .collect();
        let manual = self.app.try_state::<crate::streaming::state::StreamState>();
        items
            .into_iter()
            .filter(|item| {
                local.contains(&item.source_id)
                    || manual
                        .as_ref()
                        .map(|state| {
                            state
                                .manual
                                .is_complete(&crate::commands::media::asset_hash(
                                    &item.source_id,
                                    &item.path,
                                ))
                        })
                        .unwrap_or(false)
            })
            .collect()
    }

    /// Build a `QueueItem` list from track keys (`sourceId::path`). Keys that
    /// lack a separator are dropped (they are not playable).
    fn items_from_keys(keys: &[String]) -> Vec<QueueItem> {
        keys.iter()
            .filter_map(|key| {
                let sep = key.find(KEY_SEPARATOR)?;
                if sep == 0 || sep + KEY_SEPARATOR.len() >= key.len() {
                    return None;
                }
                Some(QueueItem {
                    source_id: key[..sep].to_string(),
                    path: key[sep + KEY_SEPARATOR.len()..].to_string(),
                })
            })
            .collect()
    }

    /// Split a key into its parts, returning None for malformed keys.
    fn split_key(key: &str) -> Option<(String, String)> {
        let sep = key.find(KEY_SEPARATOR)?;
        if sep == 0 || sep + KEY_SEPARATOR.len() >= key.len() {
            return None;
        }
        Some((
            key[..sep].to_string(),
            key[sep + KEY_SEPARATOR.len()..].to_string(),
        ))
    }

    /// Replace the whole queue (e.g. "play these tracks starting here").
    ///
    /// `cached_only` narrows the request to tracks that can play without the
    /// network (local files or completed manual cache entries). When
    /// `smart_order` is set the queue is the analysed smart-transition order and
    /// shuffle is ignored for its whole lifetime.
    pub fn set_queue(
        &self,
        keys: Vec<String>,
        start_key: Option<&str>,
        cached_only: bool,
        playlist_id: Option<String>,
        smart_order: Option<Vec<String>>,
    ) {
        // A new queue invalidates the previous playlist's plans; the caller arms
        // the new ones after the queue is installed.
        let mut items = Self::items_from_keys(&keys);
        if cached_only {
            items = self.cached_items(items);
        }
        let mut inner = self.inner.lock().unwrap();
        self.clear_transition_plans();
        inner.preview = None;
        inner.queue_id += 1;
        inner.playlist_id = playlist_id;
        inner.before_sort = None;
        inner.cached_only = cached_only;
        inner.order_locked = false;
        inner.base_queue = items.clone();
        let (queue, index) = if inner.shuffle && !items.is_empty() {
            // Keep the chosen start first, then shuffle the remainder.
            if let Some(index) =
                start_key.and_then(|key| items.iter().position(|t| track_key(t) == key))
            {
                let start = items.remove(index);
                let mut shuffled = Self::shuffled(items);
                shuffled.insert(0, start);
                (shuffled, 0i64)
            } else {
                (Self::shuffled(items), 0)
            }
        } else {
            let index = start_key
                .and_then(Self::split_key)
                .and_then(|start| {
                    items
                        .iter()
                        .position(|item| item.source_id == start.0 && item.path == start.1)
                })
                .map(|i| i as i64)
                .unwrap_or(0);
            (items, index)
        };
        inner.queue = queue;
        inner.index = if inner.queue.is_empty() { -1 } else { index };
        if let Some(order) = smart_order.filter(|_| !inner.queue.is_empty()) {
            inner.before_sort = Some(inner.queue.clone());
            let rank: std::collections::HashMap<_, _> = order
                .iter()
                .enumerate()
                .map(|(i, k)| (k.as_str(), i))
                .collect();
            inner.queue.sort_by_cached_key(|item| {
                rank.get(track_key(item).as_str())
                    .copied()
                    .unwrap_or(usize::MAX)
            });
            inner.index = start_key
                .and_then(|key| inner.queue.iter().position(|t| track_key(t) == key))
                .map_or(0, |i| i as i64);
            inner.order_locked = true;
        }
        // Starting a queue is an explicit play request from the user, so load and
        // begin playback immediately. A cached-only queue that filtered down to
        // nothing must not start the engine.
        inner.playing = !inner.queue.is_empty();
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.apply_current(true);
        self.emit(snapshot);
    }

    /// Reselect the current queue item (same track) without changing order.
    pub fn select_index(&self, index: i64) {
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        if inner.queue.is_empty() || index < 0 || index as usize >= inner.queue.len() {
            return;
        }
        let reselecting = inner.index >= 0
            && (index as usize) < inner.queue.len()
            && inner.queue[index as usize]
                == (if inner.index >= 0 {
                    inner.queue[inner.index as usize].clone()
                } else {
                    inner.queue[index as usize].clone()
                });
        inner.index = index;
        // Selecting a track (from the queue / a list) is an explicit play request.
        inner.playing = true;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        if reselecting {
            // Same media: bump the nonce so the engine restarts cleanly.
            self.bump_nonce();
        } else {
            self.apply_current(true);
        }
        self.emit(snapshot);
    }

    /// Toggle play/pause.
    pub fn toggle(&self) {
        let mut inner = self.inner.lock().unwrap();
        let was_playing = inner.playing;
        inner.playing = !inner.playing;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        if was_playing {
            let _ = self.engine.send(Command::Pause);
        } else {
            // If nothing is loaded yet, load the current item; otherwise just
            // resume the already-loaded track.
            if self.current_loaded() {
                let _ = self.engine.send(Command::Play);
            } else {
                self.apply_current(true);
            }
        }
        self.emit(snapshot);
    }

    /// Explicit play (resume).
    pub fn play(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.playing = true;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        if self.current_loaded() {
            let _ = self.engine.send(Command::Play);
        } else {
            self.apply_current(true);
        }
        self.emit(snapshot);
    }

    /// Resume after a transient audio interruption (phone call, assistant,
    /// another app taking focus). The OS may have disconnected the output
    /// stream while we were paused, so force a rebuild before resuming; merely
    /// clearing the pause flag would leave the silent, dead stream in place.
    pub fn resume_after_interruption(&self) {
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        inner.playing = true;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        if self.current_loaded() {
            let _ = self.engine.send(Command::Rebuild);
            let _ = self.engine.send(Command::Play);
        } else {
            self.apply_current(true);
        }
        self.emit(snapshot);
    }

    /// Explicit pause.
    pub fn pause(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.playing = false;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        let _ = self.engine.send(Command::Pause);
        self.emit(snapshot);
    }

    /// Seek to an absolute position (seconds). Drives the engine directly so the
    /// native MediaSession's scrub bar works without the webview.
    pub fn seek(&self, position_secs: f64) {
        if !position_secs.is_finite() || position_secs < 0.0 {
            return;
        }
        self.reset_transition();
        let _ = self.engine.send(Command::Seek { position_secs });
    }

    /// Apply a transport action coming from an OS media surface (desktop souvlaki
    /// or the native Android MediaSession). Both platforms funnel through here so
    /// the control logic lives in exactly one place.
    pub fn apply_control(&self, action: &str, value: Option<f64>) {
        match action {
            "play" => self.play(),
            "resume" => self.resume_after_interruption(),
            "pause" => self.pause(),
            "toggle" => self.toggle(),
            "next" => self.next(),
            "previous" => self.previous(),
            "stop" => self.pause(),
            "seek" => {
                if let Some(millis) = value {
                    self.seek(millis / 1000.0);
                }
            }
            "seekBy" => {
                let delta = value.unwrap_or(0.0);
                let current = self.engine.shared().position_ms() as f64 / 1000.0;
                self.seek((current + delta).max(0.0));
            }
            "volume" => {
                let v = value.unwrap_or(0.0).clamp(0.0, 1.0);
                self.engine.shared().set_volume_percent(v * 100.0);
            }
            _ => {}
        }
    }

    /// Push the current playback to the OS media controls. Called by the engine
    /// events thread so reporting no longer depends on the webview. Metadata is
    /// derived from `source_id::path` by the media-control module.
    pub fn apply_to_media_control(&self) {
        let app = match self.engine.shared().app_handle() {
            Some(app) => app,
            None => return,
        };
        let inner = self.inner.lock().unwrap();
        let item = inner
            .index
            .try_into()
            .ok()
            .filter(|&i: &usize| i < inner.queue.len())
            .map(|i| inner.queue[i].clone());
        let playing = inner.playing;
        drop(inner);
        let shared = self.engine.shared();
        let state = shared.snapshot();
        match item {
            Some(item) => crate::platform::media_control::push_update(
                &app,
                &item.source_id,
                &item.path,
                state.duration_ms,
                state.position_ms,
                state.playing && playing,
                // MediaControlPayload uses the frontend's 0..100 convention.
                shared.volume_percent() as f64,
            ),
            None => crate::platform::media_control::push_update(&app, "", "", 0.0, 0.0, false, 0.0),
        }
    }

    /// Advance to the next track (honouring repeat-one / repeat-all / end).
    pub fn next(&self) {
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        if inner.queue.is_empty() {
            return;
        }
        if inner.repeat == RepeatMode::One {
            // Restart the current track; no index change.
            let snapshot = self.snapshot_locked(&inner);
            drop(inner);
            self.bump_nonce();
            self.emit(snapshot);
            return;
        }
        let mut next_index = inner.index + 1;
        if next_index >= inner.queue.len() as i64 {
            if inner.repeat != RepeatMode::All {
                // End of queue: stop, do not advance.
                inner.playing = false;
                let snapshot = self.snapshot_locked(&inner);
                drop(inner);
                let _ = self.engine.send(Command::Pause);
                self.emit(snapshot);
                return;
            }
            if inner.shuffle && !inner.order_locked && inner.queue.len() > 1 {
                let current = inner.queue[inner.index as usize].clone();
                let mut reshuffled = Self::shuffled(inner.queue.clone());
                // Avoid starting the new cycle on the same track.
                if reshuffled[0] == current && reshuffled.len() > 1 {
                    reshuffled.swap(0, 1);
                }
                inner.queue = reshuffled;
            }
            next_index = 0;
        }
        inner.index = next_index;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.apply_current(true);
        self.emit(snapshot);
    }

    /// Go to the previous track.
    pub fn previous(&self) {
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        if inner.queue.is_empty() {
            return;
        }
        if inner.repeat == RepeatMode::One {
            let snapshot = self.snapshot_locked(&inner);
            drop(inner);
            self.bump_nonce();
            self.emit(snapshot);
            return;
        }
        let prev_index = if inner.index <= 0 {
            inner.queue.len() as i64 - 1
        } else {
            inner.index - 1
        };
        inner.index = prev_index;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.apply_current(true);
        self.emit(snapshot);
    }

    /// Toggle shuffle. When turning on, reshuffle keeping the current track
    /// first; when off, restore the base order and re-locate the current track.
    pub fn toggle_shuffle(&self) {
        // Only explicit smart ordering locks shuffle.
        if self.inner.lock().unwrap().order_locked {
            return;
        }
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        inner.shuffle = !inner.shuffle;
        let current = inner
            .index
            .try_into()
            .ok()
            .filter(|&i: &usize| i < inner.queue.len())
            .map(|i| inner.queue[i].clone());
        if inner.shuffle {
            if let Some(current) = current {
                let rest: Vec<QueueItem> = inner
                    .queue
                    .iter()
                    .filter(|item| item != &&current)
                    .cloned()
                    .collect();
                let mut shuffled = Self::shuffled(rest);
                shuffled.insert(0, current);
                inner.queue = shuffled;
                inner.index = 0;
            } else {
                inner.queue = Self::shuffled(inner.queue.clone());
                inner.index = -1;
            }
        } else {
            let base = if inner.base_queue.is_empty() {
                inner.queue.clone()
            } else {
                inner.base_queue.clone()
            };
            inner.queue = base;
            inner.index = match &current {
                Some(current) => inner
                    .queue
                    .iter()
                    .position(|item| item == current)
                    .map(|i| i as i64)
                    .unwrap_or(0),
                None => 0,
            };
        }
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.emit(snapshot);
    }

    /// Cycle repeat mode (off -> all -> one -> off).
    pub fn cycle_repeat(&self) {
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        inner.repeat = inner.repeat.cycle();
        // One implies shuffle off for a sane cycle, matching the frontend.
        if inner.repeat == RepeatMode::One && inner.shuffle && !inner.order_locked {
            inner.shuffle = false;
            let base = if inner.base_queue.is_empty() {
                inner.queue.clone()
            } else {
                inner.base_queue.clone()
            };
            let current = inner
                .index
                .try_into()
                .ok()
                .filter(|&i: &usize| i < inner.queue.len())
                .map(|i| inner.queue[i].clone());
            inner.queue = base;
            inner.index = match &current {
                Some(current) => inner
                    .queue
                    .iter()
                    .position(|item| item == current)
                    .map(|i| i as i64)
                    .unwrap_or(0),
                None => 0,
            };
        }
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.emit(snapshot);
    }

    /// Set shuffle explicitly (used for restore / settings).
    pub fn set_shuffle(&self, on: bool) {
        if self.inner.lock().unwrap().order_locked {
            return;
        }
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        if inner.shuffle == on {
            return;
        }
        inner.shuffle = on;
        let current = inner
            .index
            .try_into()
            .ok()
            .filter(|&i: &usize| i < inner.queue.len())
            .map(|i| inner.queue[i].clone());
        if on {
            if let Some(current) = current {
                let rest: Vec<QueueItem> = inner
                    .queue
                    .iter()
                    .filter(|item| item != &&current)
                    .cloned()
                    .collect();
                let mut shuffled = Self::shuffled(rest);
                shuffled.insert(0, current);
                inner.queue = shuffled;
                inner.index = 0;
            }
        } else {
            let base = if inner.base_queue.is_empty() {
                inner.queue.clone()
            } else {
                inner.base_queue.clone()
            };
            inner.queue = base;
            inner.index = match &current {
                Some(current) => inner
                    .queue
                    .iter()
                    .position(|item| item == current)
                    .map(|i| i as i64)
                    .unwrap_or(0),
                None => 0,
            };
        }
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.emit(snapshot);
    }

    /// Restore the queue + position from persisted state. `keys` is the saved
    /// queue; `index` is the saved index; `current_key` anchors the position
    /// when present (more reliable than a stale index). Returns false when the
    /// queue could not be rebuilt.
    pub fn restore(
        &self,
        keys: &[String],
        index: i64,
        current_key: Option<&str>,
        playlist_id: Option<String>,
        before_sort: Option<Vec<String>>,
    ) -> bool {
        let items = Self::items_from_keys(keys);
        if items.is_empty() {
            return false;
        }
        let mut inner = self.inner.lock().unwrap();
        self.clear_transition_plans();
        inner.preview = None;
        inner.playlist_id = playlist_id;
        inner.queue_id += 1;
        // An older or edited resume record must not inject unrelated entries.
        inner.before_sort = before_sort
            .filter(|original| {
                let mut actual = keys.to_vec();
                let mut saved = original.clone();
                actual.sort();
                saved.sort();
                actual == saved
            })
            .map(|q| Self::items_from_keys(&q));
        inner.order_locked = inner.before_sort.is_some();
        inner.cached_only = false;
        inner.base_queue = inner.before_sort.clone().unwrap_or_else(|| items.clone());
        // Restore preserves the stored (possibly shuffled) order verbatim; we do
        // not re-shuffle on restore, because the saved order *is* the user's
        // order. Shuffle state itself is restored separately via set_shuffle.
        inner.queue = items;
        let anchor = current_key
            .and_then(Self::split_key)
            .and_then(|current| {
                inner
                    .queue
                    .iter()
                    .position(|item| item.source_id == current.0 && item.path == current.1)
            })
            .map(|i| i as i64);
        inner.index = anchor
            .filter(|_| anchor.is_some())
            .or_else(|| {
                if index >= 0 && (index as usize) < inner.queue.len() {
                    Some(index)
                } else {
                    Some(0)
                }
            })
            .unwrap_or(0);
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        // Do not auto-load on restore; the engine state (and play intent) is
        // applied lazily once the UI requests playback or the resume playhead.
        self.emit(snapshot);
        true
    }

    /// Reject delayed analysis results for another queue or a superseded shuffle.
    pub fn set_transition_plans(
        &self,
        queue_id: u64,
        keys: &[String],
        plans: Vec<PlaybackTransition>,
    ) -> bool {
        let inner = self.inner.lock().unwrap();
        if inner.preview.is_some()
            || inner.queue_id != queue_id
            || !inner.queue.iter().map(track_key).eq(keys.iter().cloned())
        {
            return false;
        }
        self.reset_transition();
        self.transition.lock().unwrap().plans = plans;
        true
    }

    fn clear_transition_plans(&self) {
        self.reset_transition();
        self.transition.lock().unwrap().plans.clear();
    }

    /// Queue tracks to play immediately after the current one ("Play next").
    ///
    /// A track that is already queued is *moved* to the slot after the current
    /// one instead of being duplicated, so choosing play-next for a song further
    /// down pulls it forward. When nothing is queued yet, the request starts a
    /// new queue from these tracks and plays the first one.
    pub fn play_next(&self, keys: &[String], cached_only: bool) {
        let mut items = Self::items_from_keys(keys);
        if cached_only {
            items = self.cached_items(items);
        }
        if items.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        if inner.queue.is_empty() {
            inner.cached_only = cached_only;
            inner.base_queue = items.clone();
            inner.queue = items;
            inner.index = 0;
            inner.playing = true;
            let snapshot = self.snapshot_locked(&inner);
            drop(inner);
            self.apply_current(true);
            self.emit(snapshot);
            return;
        }
        let current = inner
            .index
            .try_into()
            .ok()
            .filter(|&i: &usize| i < inner.queue.len())
            .map(|i| inner.queue[i].clone());
        // The playing track is already "next" in the sense that matters here;
        // never duplicate it. Everything else is removed from wherever it sits
        // and re-inserted directly after the current item.
        let targets: Vec<QueueItem> = items
            .into_iter()
            .filter(|item| current.as_ref() != Some(item))
            .collect();
        if targets.is_empty() {
            return;
        }
        fn insert_after(
            list: &mut Vec<QueueItem>,
            current: Option<&QueueItem>,
            targets: &[QueueItem],
        ) {
            list.retain(|item| !targets.contains(item));
            let at = current
                .and_then(|current| list.iter().position(|item| item == current))
                .map(|i| i + 1)
                .unwrap_or(0);
            for (offset, item) in targets.iter().enumerate() {
                list.insert((at + offset).min(list.len()), item.clone());
            }
        }
        insert_after(&mut inner.queue, current.as_ref(), &targets);
        insert_after(&mut inner.base_queue, current.as_ref(), &targets);
        if let Some(original) = &mut inner.before_sort {
            insert_after(original, current.as_ref(), &targets);
        }
        if inner.base_queue.is_empty() {
            inner.base_queue = inner.queue.clone();
        }
        inner.index = current
            .and_then(|current| inner.queue.iter().position(|item| item == &current))
            .map(|i| i as i64)
            .unwrap_or(0);
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        // Queueing does not change what is currently loaded; only the upcoming
        // order is emitted so the UI's "Next up" list updates immediately.
        self.emit(snapshot);
    }

    pub fn reorder(&self, queue_id: u64, order: Option<Vec<String>>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.queue_id != queue_id
            || inner.preview.is_some()
            || inner.order_locked == order.is_some()
        {
            return;
        }
        self.clear_transition_plans();
        inner.set_order(order.as_deref());
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.emit(snapshot);
    }

    /// Audition through the same decoder, scheduler and envelopes as normal playback.
    pub fn preview(&self, plan: Option<PlaybackTransition>) {
        let mut inner = self.inner.lock().unwrap();
        let seek;
        if let Some(plan) = plan {
            if inner.preview.is_some() {
                return;
            }
            let queue = Self::items_from_keys(&[plan.from.clone(), plan.to.clone()]);
            if queue.len() != 2 {
                return;
            }
            let position = self.engine.shared().position_ms() / 1000.0;
            let queue_id = inner.queue_id.wrapping_add(1);
            let previous = std::mem::replace(
                &mut *inner,
                Inner {
                    base_queue: queue.clone(),
                    queue,
                    queue_id,
                    playing: true,
                    order_locked: true,
                    ..Default::default()
                },
            );
            self.reset_transition();
            let plans = std::mem::take(&mut self.transition.lock().unwrap().plans);
            seek = (plan.out_at - 5.0).max(0.0);
            inner.preview = Some(Box::new(Preview {
                previous,
                plans,
                position,
                started: std::time::Instant::now(),
                finish: plan.in_at + plan.blend_secs * plan.tempo_ratio as f64 + 5.0,
            }));
            self.transition.lock().unwrap().plans = vec![plan];
        } else if let Some(saved) = inner.preview.take() {
            self.reset_transition();
            let next_id = inner.queue_id.wrapping_add(1);
            *inner = saved.previous;
            inner.queue_id = next_id;
            seek = saved.position;
            self.transition.lock().unwrap().plans = saved.plans;
        } else {
            return;
        }
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.apply_current(true);
        if snapshot.has_track && seek > 0.0 {
            let _ = self.engine.send(Command::Seek {
                position_secs: seek,
            });
        }
        self.emit(snapshot);
    }

    fn reset_transition(&self) {
        let mut runtime = self.transition.lock().unwrap();
        runtime.phase = FadePhase::Idle;
        // Invalidate any in-flight preparation and stop a live crossfade; the
        // engine restores the audible deck to unity through its gain ramp.
        runtime.crossfade_token = runtime.crossfade_token.wrapping_add(1);
        let was_active = runtime
            .last_status
            .as_ref()
            .map(|status| status.active)
            .unwrap_or(false);
        runtime.last_status = Some(TransitionStatus::inactive());
        drop(runtime);
        let _ = self.engine.send(Command::CancelCrossfade);
        self.engine.shared().set_transition_gain(1.0);
        // `on_tick` only runs while playing, so a seek/stop during a paused
        // fade would otherwise leave the indicator on screen forever.
        if was_active {
            self.emit_transition(&TransitionStatus::inactive());
        }
    }

    /// Drive the smart-transition envelope. Called from the engine events thread
    /// every 50 ms, so the fade stays smooth without another timer.
    pub fn on_tick(&self, state: &AudioState) {
        {
            let inner = self.inner.lock().unwrap();
            if let Some(preview) = &inner.preview {
                if preview.started.elapsed().as_secs() > 60
                    || (inner.index == 1 && state.position_ms / 1000.0 >= preview.finish)
                {
                    drop(inner);
                    self.preview(None);
                    return;
                }
            }
        }
        if !state.playing {
            return;
        }
        let (current, next, queue_id) = {
            let inner = self.inner.lock().unwrap();
            let index: usize = match inner.index.try_into() {
                Ok(index) => index,
                Err(_) => return,
            };
            let current = inner.queue.get(index).map(track_key);
            let next = if inner.repeat == RepeatMode::One {
                None
            } else if index + 1 < inner.queue.len() {
                Some(track_key(&inner.queue[index + 1]))
            } else if inner.repeat == RepeatMode::All && !inner.queue.is_empty() {
                Some(track_key(&inner.queue[0]))
            } else {
                None
            };
            (current, next, inner.queue_id)
        };
        let position = state.position_ms / 1000.0;
        let track_duration = state.duration_ms / 1000.0;
        let shared = self.engine.shared();
        let mut runtime = self.transition.lock().unwrap();
        let matches =
            |from: &str, to: &str| current.as_deref() == Some(from) && next.as_deref() == Some(to);
        let cancel = || {
            let _ = self.engine.send(Command::CancelCrossfade);
            shared.set_transition_gain(1.0);
        };
        let mut handover = None;
        runtime.phase = match std::mem::take(&mut runtime.phase) {
            FadePhase::Idle => {
                let plan = runtime.plans.iter().find(|p| matches(&p.from, &p.to));
                let Some(plan) = plan else { return };
                let out_at = if plan.technique == "natural" && track_duration > 0.0 {
                    (track_duration - plan.blend_secs).max(0.0)
                } else {
                    plan.out_at
                };
                let lead = (out_at - position) / shared.effective_rate();
                if lead > prepare_lead(plan.blend_secs) {
                    return;
                }
                let Some((source, path)) = Self::split_key(&plan.from) else {
                    return;
                };
                if !shared.is_loaded(&source, &path) {
                    return;
                }
                let mut plan = plan.clone();
                plan.out_at = out_at;
                if lead < MIN_LEAD {
                    FadePhase::Skipped {
                        from: plan.from,
                        to: plan.to,
                    }
                } else if let Some((source_id, path)) = Self::split_key(&plan.to) {
                    runtime.crossfade_token = runtime.crossfade_token.wrapping_add(1);
                    let token = runtime.crossfade_token;
                    let _ = self.engine.send(Command::PrepareCrossfade {
                        token,
                        source_id,
                        path,
                        in_at: plan.in_at,
                        tempo_ratio: plan.tempo_ratio,
                        tempo_ramp_secs: plan.tempo_ramp_secs,
                    });
                    FadePhase::Preparing { plan, token }
                } else {
                    FadePhase::Idle
                }
            }
            FadePhase::Skipped { from, to } if matches(&from, &to) => {
                FadePhase::Skipped { from, to }
            }
            FadePhase::Skipped { .. } => FadePhase::Idle,
            FadePhase::Preparing { plan, token } => {
                let state = shared.crossfade_state();
                let window = start_window(&plan, position, track_duration);
                if !matches(&plan.from, &plan.to) {
                    cancel();
                    FadePhase::Idle
                } else if state == CrossfadeState::Failed
                    || (position >= plan.out_at && window.is_none())
                {
                    cancel();
                    FadePhase::Skipped {
                        from: plan.from,
                        to: plan.to,
                    }
                } else if let (true, CrossfadeState::Ready, Some((out_at, blend_secs, shape))) =
                    (position >= plan.out_at, state, window)
                {
                    let _ = self.engine.send(Command::StartCrossfade {
                        token,
                        blend_secs,
                        in_gain: plan.in_gain,
                        out_at,
                        handoff: plan.handoff,
                        shape,
                    });
                    FadePhase::Crossfading { plan }
                } else {
                    FadePhase::Preparing { plan, token }
                }
            }
            FadePhase::Crossfading { plan } => {
                if shared.take_crossfade_state(CrossfadeState::Done) {
                    handover = Some(plan.to);
                    FadePhase::Idle
                } else if !matches(&plan.from, &plan.to) {
                    cancel();
                    FadePhase::Idle
                } else if matches!(
                    shared.crossfade_state(),
                    CrossfadeState::Failed | CrossfadeState::None
                ) {
                    cancel();
                    FadePhase::Skipped {
                        from: plan.from,
                        to: plan.to,
                    }
                } else {
                    FadePhase::Crossfading { plan }
                }
            }
        };
        let status = match &runtime.phase {
            FadePhase::Preparing { plan, .. } if position < plan.out_at => {
                let left = ((plan.out_at - position) / shared.effective_rate()).ceil() as f32;
                TransitionStatus {
                    active: true,
                    phase: "preparing",
                    progress: 0.0,
                    from: plan.from.clone(),
                    to: plan.to.clone(),
                    blend_secs: plan.blend_secs as f32,
                    starts_in: left,
                    seconds_left: left,
                }
            }
            FadePhase::Crossfading { plan } => TransitionStatus {
                active: true,
                phase: "crossfading",
                progress: (shared.fade_progress().unwrap_or_default() * 100.0).round() / 100.0,
                from: plan.from.clone(),
                to: plan.to.clone(),
                blend_secs: plan.blend_secs as f32,
                starts_in: 0.0,
                seconds_left: shared.fade_seconds_left().ceil(),
            },
            _ => TransitionStatus::inactive(),
        };
        let status_changed = runtime.last_status.as_ref() != Some(&status);
        if status_changed {
            runtime.last_status = Some(status.clone());
        }
        drop(runtime);

        if let Some(to) = handover {
            // The engine already switched to the incoming deck; only the queue
            // index needs to follow so the UI and the next plan agree.
            self.on_handover(&to, queue_id, current.as_deref());
        }

        if status_changed {
            self.emit_transition(&status);
        }
    }

    /// The overlapping crossfade promoted its incoming deck to the audible one.
    /// Advance the queue index to that track *without* reloading the engine,
    /// because the incoming deck is already playing at the right position.
    fn on_handover(&self, to: &str, queue_id: u64, from: Option<&str>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.queue_id != queue_id
            || inner
                .queue
                .get(inner.index as usize)
                .map(track_key)
                .as_deref()
                != from
            || inner.queue.is_empty()
        {
            return;
        }
        let len = inner.queue.len() as i64;
        let current = inner.index.rem_euclid(len);
        // At a shuffled repeat boundary the new first song is already audible.
        // Shuffle the rest without repeating the same cycle.
        if current + 1 == len
            && inner.shuffle
            && !inner.order_locked
            && track_key(&inner.queue[0]) == to
        {
            let rest = inner.queue.split_off(1);
            inner.queue.extend(Self::shuffled(rest));
        }
        let mut found = None;
        for offset in 1..=len {
            let index = (current + offset).rem_euclid(len);
            if track_key(&inner.queue[index as usize]) == to {
                found = Some(index);
                break;
            }
        }
        let Some(index) = found else {
            return;
        };
        inner.index = index;
        inner.playing = true;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.emit(snapshot);
    }

    /// Called by the engine events thread when the current track ends. Advances
    /// the queue the same way a user "next" would, then loads. This is what lets
    /// auto-advance survive a dead webview.
    pub fn on_ended(&self) {
        self.reset_transition();
        let mut inner = self.inner.lock().unwrap();
        if inner.preview.is_some() && inner.index == 1 {
            drop(inner);
            self.preview(None);
            return;
        }
        if let Some(preview) = &mut inner.preview {
            preview.finish = 5.0;
        }
        if inner.queue.is_empty() {
            return;
        }
        if inner.repeat == RepeatMode::One {
            let snapshot = self.snapshot_locked(&inner);
            drop(inner);
            // Restart the same track.
            self.bump_nonce();
            self.emit(snapshot);
            return;
        }
        let mut next_index = inner.index + 1;
        if next_index >= inner.queue.len() as i64 {
            if inner.repeat != RepeatMode::All {
                inner.playing = false;
                let snapshot = self.snapshot_locked(&inner);
                drop(inner);
                self.emit(snapshot);
                return;
            }
            if inner.shuffle && !inner.order_locked && inner.queue.len() > 1 {
                let current = inner.queue[inner.index as usize].clone();
                let mut reshuffled = Self::shuffled(inner.queue.clone());
                if reshuffled[0] == current && reshuffled.len() > 1 {
                    reshuffled.swap(0, 1);
                }
                inner.queue = reshuffled;
            }
            next_index = 0;
        }
        inner.index = next_index;
        let snapshot = self.snapshot_locked(&inner);
        drop(inner);
        self.apply_current(true);
        self.emit(snapshot);
    }

    /// Load the current item into the engine, matching the play intent.
    fn apply_current(&self, follow_intent: bool) {
        let inner = self.inner.lock().unwrap();
        let item = inner
            .index
            .try_into()
            .ok()
            .filter(|&i: &usize| i < inner.queue.len())
            .map(|i| inner.queue[i].clone());
        let autoplay = if follow_intent { inner.playing } else { false };
        drop(inner);
        match item {
            Some(item) => {
                let _ = self.engine.send(Command::Load {
                    source_id: item.source_id,
                    path: item.path,
                    autoplay,
                });
            }
            None => {
                let _ = self.engine.send(Command::Stop);
            }
        }
    }

    /// Whether the engine currently holds the item we consider "current".
    fn current_loaded(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        let item = inner
            .index
            .try_into()
            .ok()
            .filter(|&i: &usize| i < inner.queue.len())
            .map(|i| inner.queue[i].clone());
        drop(inner);
        match item {
            Some(item) => self.engine.shared().is_loaded(&item.source_id, &item.path),
            None => false,
        }
    }

    fn bump_nonce(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.nonce += 1;
        let nonce = inner.nonce;
        drop(inner);
        // A same-track restart: reload with the current play intent. The engine
        // treats a fresh Load as a full restart of the decoder.
        self.apply_current(true);
        // Surface the nonce so the webview can mirror it if it cares; we do not
        // depend on it for engine behaviour any more (apply_current reloads).
        let _ = nonce;
    }

    fn snapshot_locked(&self, inner: &Inner) -> ContextSnapshot {
        let current = inner
            .index
            .try_into()
            .ok()
            .filter(|&i: &usize| i < inner.queue.len())
            .map(|i| inner.queue[i].clone());
        ContextSnapshot {
            playlist_id: inner.playlist_id.clone(),
            queue_id: inner.queue_id,
            previewing: inner.preview.is_some(),
            before_sort: inner
                .before_sort
                .as_ref()
                .map(|q| q.iter().map(track_key).collect()),
            queue: inner
                .queue
                .iter()
                .map(|item| format!("{}{}{}", item.source_id, KEY_SEPARATOR, item.path))
                .collect(),
            queue_index: inner.index,
            shuffle: inner.shuffle,
            repeat: inner.repeat,
            has_track: current.is_some(),
            current_source_id: current.as_ref().map(|item| item.source_id.clone()),
            current_path: current.as_ref().map(|item| item.path.clone()),
            is_playing: inner.playing,
            order_locked: inner.order_locked,
        }
    }

    /// Build a snapshot without holding the lock (used by the command layer).
    pub fn snapshot(&self) -> ContextSnapshot {
        let inner = self.inner.lock().unwrap();
        self.snapshot_locked(&inner)
    }

    fn shuffled<T: Clone>(mut items: Vec<T>) -> Vec<T> {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        // Deterministic-ish shuffle using a simple Fisher-Yates with a
        // time-seeded RNG; exact reproducibility is not required here.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut hasher = DefaultHasher::new();
        seed.hash(&mut hasher);
        let mut rng = hasher.finish();
        let len = items.len();
        for i in (1..len).rev() {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let j = (rng >> 33) as usize % (i + 1);
            items.swap(i, j);
        }
        items
    }

    fn emit(&self, snapshot: ContextSnapshot) {
        if let Some(app) = self.engine.shared().app_handle() {
            let _ = app.emit("playback:changed", snapshot);
        }
    }

    /// Push live smart-transition progress to the webview.
    fn emit_transition(&self, status: &TransitionStatus) {
        if let Some(app) = self.engine.shared().app_handle() {
            let _ = app.emit("playback:transition", status);
        }
    }
}

/// Poll the native Android MediaSession action queue and drive the context.
///
/// On Android the webview cannot be relied upon to poll (it is throttled or
/// killed in the background), so the Rust event thread does it instead. It is a
/// no-op on non-Android targets (the native bridge is not compiled in).
#[cfg(target_os = "android")]
pub fn drain_media_control(app: &AppHandle) {
    let raw = match crate::platform::android::media_control_take_control() {
        Ok(Some(raw)) => raw,
        _ => return,
    };
    // The Android bridge parks a JSON command (`{"action":"play","value":...}`),
    // the same shape the desktop souvlaki path emits. The webview used to
    // `JSON.parse` it before matching on `action`; do the same here so a
    // command is not silently dropped by a literal string comparison.
    let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok();
    let action = parsed
        .as_ref()
        .and_then(|value| {
            value
                .get("action")
                .and_then(|a| a.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| raw.clone());
    let value = parsed
        .as_ref()
        .and_then(|value| value.get("value").and_then(|v| v.as_f64()));
    let context = match app.try_state::<PlaybackContext>() {
        Some(context) => context,
        None => return,
    };
    context.apply_control(&action, value);
}

/// Begin a lightweight timer that drains the Android MediaSession queue.
///
/// Spawned once at startup; only does work on Android. Lives for the process.
#[cfg(target_os = "android")]
pub fn start_media_control_poller(app: AppHandle) {
    if let Err(error) = std::thread::Builder::new()
        .name("welkin-media-control".to_string())
        .spawn(move || loop {
            // 100 ms keeps a lock-screen pause or an unplugged-headphone
            // ACTION_AUDIO_BECOMING_NOISY ahead of the speaker reroute.
            std::thread::sleep(Duration::from_millis(100));
            drain_media_control(&app);
        })
    {
        log::error!("failed to start media-control poller: {error}");
    }
}

/// On non-Android targets there is nothing to poll; the OS media controls feed
/// the webview (desktop) through souvlaki events, which the webview forwards to
/// the Rust context commands. Provide a no-op so callers need no cfg.
#[cfg(not(target_os = "android"))]
pub fn start_media_control_poller(_app: AppHandle) {}

#[cfg(test)]
mod transition_tests {
    use super::*;
    #[test]
    fn sorting_only_moves_upcoming_tracks_and_unlock_restores_shuffle() {
        let keys = ["s::a", "s::b", "s::c", "s::d"].map(String::from);
        let queue = PlaybackContext::items_from_keys(&keys);
        let mut state = Inner {
            queue: queue.clone(),
            index: 1,
            shuffle: true,
            ..Default::default()
        };
        state.set_order(Some(&[keys[3].clone(), keys[2].clone()]));
        assert_eq!(state.queue[1], queue[1]);
        assert_eq!(state.queue[2], queue[3]);
        state.index = 2;
        state.set_order(None);
        assert_eq!(state.queue, queue);
        assert_eq!(state.index, 3);
        assert!(state.shuffle && !state.order_locked);
    }
    #[test]
    fn late_start_requires_an_untrimmed_deck_and_time_left() {
        let mut p = PlaybackTransition {
            from: "a".into(),
            to: "b".into(),
            out_at: 197.0,
            in_at: 0.0,
            blend_secs: 3.0,
            tempo_ratio: 1.0,
            in_gain: 1.0,
            handoff: 0.5,
            technique: "natural".into(),
            tempo_ramp_secs: 0.0,
        };
        assert_eq!(
            start_window(&p, 197.5, 200.0),
            Some((197.5, 2.5, FadeShape::Natural))
        );
        assert!(start_window(&p, 199.8, 200.0).is_none());
        p.in_at = 16.0;
        assert!(start_window(&p, 197.5, 200.0).is_none());
    }
}
