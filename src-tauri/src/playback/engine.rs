// Copyright 2026 Atemukesu
// SPDX-License-Identifier: GPL-3.0-only

//! The playback engine: a decode worker thread feeding a ring buffer that
//! `rodio`'s output callback drains.
//!
//! * A `Shared` snapshot (atomics + a couple of mutexes) is the only state read
//!   by the transport commands and the event emitter; it never touches the
//!   audio thread.
//! * The worker owns the `OutputStream` (platform streams are not `Send`, so it
//!   must stay on the thread that built it), the current `Decoder` and the ring
//!   producer. Commands arrive over an `mpsc` channel.
//! * `RingSource` is a non-blocking `Source` handed to the mixer. It yields
//!   silence on underrun and applies volume/mute/pause, so a slow network read
//!   can never stall the realtime callback.

use std::collections::VecDeque;
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{Decoder, OutputStream, OutputStreamBuilder, Source};
use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::core::error::AppError;
use crate::playback::effects::{Effects, EffectsSettings};
use crate::playback::fade_eq::{FadeEq, BASS_CUT_DB, HIGH_CUT_DB, MID_CUT_DB};
use crate::playback::graphic_eq::{
    EqualizerState, GraphicEq, BAND_COUNT, MAX_GAIN_DB, MAX_PREAMP_DB, MIN_PREAMP_DB,
};
use crate::playback::limiter::{Limiter, LimiterSettings};
use crate::playback::source::{open_track, open_track_inactive, ReadSeek};
use crate::streaming::manual_cache::ManualCache;
use crate::streaming::stream_cache::StreamCache;

/// How often the playhead snapshot is pushed to the frontend (milliseconds).
const STATE_INTERVAL_MS: u64 = 250;
/// Decoded samples produced per decode chunk before offering them to the ring.
const DECODE_CHUNK: usize = 8192;
/// Ring buffer length in milliseconds of output (already time-stretched).
/// Keeping it short makes a tempo change audible promptly while still
/// covering normal scheduling jitter.
const BUFFER_MILLIS: usize = 400;
/// Ring buffer for the crossfade's incoming deck. It is filled off the worker
/// thread and kept full, so a slow read mid-fade cannot silently starve the
/// incoming track while the outgoing one is already fading down.
const CROSSFADE_BUFFER_MILLIS: usize = 2_000;
/// Pre-stretch this much output before starting a new source after load/seek.
const PREFILL_MILLIS: usize = 150;
/// Rebuild the output stream when the realtime callback stops draining a full
/// ring for this long while playback is requested. Covers phone-call audio
/// focus loss, a suspended AAudio stream, and endpoint takeovers that leave the
/// device list unchanged.
const STALL_REBUILD_MILLIS: u64 = 2_000;
/// Never rebuild the output stream more often than this, so a flapping device
/// or a stream that keeps erroring cannot reopen in a tight loop.
const STREAM_REBUILD_BACKOFF_MILLIS: u64 = 5_000;
/// Forward-decoding fallback is intentionally bounded. A remote stream that
/// cannot seek must not freeze the transport thread decoding minutes of audio.
const MAX_FORWARD_SEEK_SECONDS: f64 = 8.0;
const SOURCE_STATE_BLOCK: usize = 256;

/// RMS ceiling for the summed crossfade bus. Equal-power fades already keep the
/// perceived level constant, so this only catches genuinely hot material; it
/// must not be based on summed peaks, which pulled every overlap down by
/// 3–6 dB in the middle of the fade.
const BUS_RMS_CEILING: f32 = 0.70;
/// Never pull the bus down further than this (about -2.8 dB). Past that the mix
/// is better served by the per-deck loudness match than by more headroom.
const BUS_MIN_GAIN: f32 = 0.72;
/// Per-block smoothing of the shared bus gain (256-sample blocks). Attack is
/// fast enough to catch a new peak; release is slow enough not to pump.
const BUS_ATTACK: f32 = 0.6;
const BUS_RELEASE: f32 = 0.12;

/// Shared gain that keeps the *power* of the summed crossfade bus near the
/// ceiling.
///
/// The inputs are mean squares (RMS²) of each deck over its last block. Two
/// uncorrelated decks at equal-power gains sum to the power of one deck, so
/// normal material stays at unity and the mid-fade volume sag disappears.
/// Using summed peaks here (the old behaviour) treated two ±0 dBFS masters as
/// if their peaks added coherently and attenuated the whole overlap.
fn bus_headroom(power_a: f32, power_b: f32) -> f32 {
    let combined = (power_a.max(0.0) + power_b.max(0.0)).sqrt();
    if combined > BUS_RMS_CEILING {
        (BUS_RMS_CEILING / combined).clamp(BUS_MIN_GAIN, 1.0)
    } else {
        1.0
    }
}

/// Width of the bass swap around the handoff, as a share of the overlap. The
/// two low ends never play together: the outgoing shelf falls as the incoming
/// one rises over this short window.
const BASS_SWAP_WIDTH: f32 = 0.06;
/// Width of the presence/high carve that starts at the handoff.
const PRESENCE_CARVE_WIDTH: f32 = 0.38;
/// The incoming deck's presence/highs open over this share of the overlap,
/// while it is still silent, so the dip is never heard.
const PRESENCE_IN_WIDTH: f32 = 0.20;
/// Incoming deck level before the handoff. The outgoing track stays at full
/// level, so the new one sits under it instead of starting a second complete
/// mix at t = 0.
const INCOMING_HOLD_GAIN: f32 = 0.6;
/// Handoff used when a plan predates the field (or is not finite).
const DEFAULT_HANDOFF: f32 = 0.5;
/// High-pass sweep for the `filterCut` technique: from the body to (almost)
/// everything.
const FILTER_CUT_START_HZ: f32 = 300.0;
const FILTER_CUT_END_HZ: f32 = 18_000.0;
/// After this share of a filter cut the outgoing deck starts fading too.
const FILTER_CUT_FADE_START: f32 = 0.7;
/// And the incoming deck only starts rising here.
const FILTER_CUT_ENTER: f32 = 0.5;

/// Progress of a bass-swap window, clamped to `0..=1`.
fn swap_progress(t: f32, start: f32, end: f32) -> f32 {
    if end <= start {
        return if t >= end { 1.0 } else { 0.0 };
    }
    ((t - start) / (end - start)).clamp(0.0, 1.0)
}

/// Smoothstep from `from` (at `t <= 0`) to `to` (at `t >= 1`).
///
/// Used by the post-handover tempo ramp so the rate change has zero slope at
/// both ends: the deck never lurches when the correction starts or stops.
fn ramp_value(from: f32, to: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    from + (to - from) * smooth
}

fn output_samples(rate: u32, channels: u16, millis: usize) -> usize {
    (rate as usize * millis / 1000).max(1) * channels.max(1) as usize
}

/// Interleaved output samples to drop from the incoming deck so it starts on
/// the beat the outgoing deck is currently on.
///
/// The second deck is positioned at `in_at` and held there while the outgoing
/// track runs. The scheduler tick is 50 ms, so `StartCrossfade` normally lands a
/// few tens of milliseconds after the planned Mix Out point. Without this trim
/// the incoming kick arrives late by exactly that much and stays offset for the
/// whole overlap. Returns a whole number of interleaved samples and never eats
/// more than half the prefilled ring, so the fade always has audio to start
/// from even if the scheduler stalled.
fn latency_trim_samples(elapsed: f64, rate: u32, channels: u16, ring_len: usize) -> usize {
    if !elapsed.is_finite() || elapsed <= 0.0 {
        return 0;
    }
    let channels = channels.max(1) as usize;
    let rate = rate.max(1) as f64;
    let frames = (elapsed * rate).round().max(0.0) as usize;
    let samples = frames.saturating_mul(channels);
    let cap = ring_len / 2 / channels * channels;
    samples.min(cap)
}

/// Output seconds already played past the planned Mix Out point.
///
/// `position` and `out_at` are source-time playheads, while the prepared ring
/// holds output frames. At a 1.25x rate, 50 ms of source time is 40 ms of
/// output audio, so divide by the rate before trimming frames.
fn crossfade_lag_secs(position: f64, out_at: f64, tempo: f64) -> f64 {
    if !(out_at.is_finite() && tempo.is_finite() && tempo > 0.0) {
        return 0.0;
    }
    ((position - out_at).max(0.0) / tempo).min(5.0)
}

/// Interleaved output samples produced per stretcher refill on the worker.
const STRETCH_REFILL: usize = 8192;
/// Number of output frames represented by one realtime waveform sample.
const WAVEFORM_BUCKET_FRAMES: usize = 1024;
const WAVEFORM_SLOTS: usize = 96;
const SPECTRUM_SIZE: usize = 2048;

/// A transport error surfaced to the frontend on `audio:error`.
#[derive(Clone, Serialize)]
pub struct ErrorInfo {
    pub code: String,
    pub message: String,
}

/// State of an overlapping crossfade. The context polls this to know when the
/// incoming deck has been prepared, is fading, or has taken over.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CrossfadeState {
    None = 0,
    Preparing = 1,
    Ready = 2,
    Fading = 3,
    Failed = 4,
    Done = 5,
}

impl CrossfadeState {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Preparing,
            2 => Self::Ready,
            3 => Self::Fading,
            4 => Self::Failed,
            5 => Self::Done,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpectrumPayload {
    pub sample_rate: u32,
    pub magnitudes: Vec<f32>,
}

/// State snapshot pushed on `audio:state` (and returned by `audio_state`).
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioState {
    pub playing: bool,
    pub position_ms: f64,
    pub duration_ms: f64,
    pub ended: bool,
    /// The loaded file's native sample rate (0 when nothing is loaded).
    pub sample_rate: u32,
    /// The rate the engine actually processes at: `min(file, device)`.
    pub work_rate: u32,
    /// The rate the output stream is currently opened at. This is what the
    /// quality picker controls, and it is valid even when nothing is loaded.
    pub output_rate: u32,
}

/// Limiter meter pushed on `audio:limiter` for the graph in sound settings.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimiterMeter {
    /// Peak that reached the limiter since the previous tick (linear).
    pub input_peak: f32,
    /// Peak that left the limiter since the previous tick (linear).
    pub output_peak: f32,
    /// Gain reduction currently applied, in dB (0 when not limiting).
    pub gain_reduction_db: f32,
}

/// Output device capabilities, for the audio-quality picker.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    /// Rate the output stream is currently opened at.
    pub current_rate: u32,
    /// Real music rates the device can take (deduplicated, ascending).
    pub supported_rates: Vec<u32>,
    /// Highest rate on offer: the largest of `supported_rates` (0 when nothing
    /// could be probed). Software endpoints are bounded first, so this is a real
    /// music rate rather than a plugin's `384000` fiction.
    pub max_rate: u32,
    /// The output devices currently available. On Android this is the
    /// `AudioManager.getDevices()` list (with a `device_type`); on desktop it is
    /// the cpal enumeration. Empty when none could be read.
    pub devices: Vec<DeviceEntry>,
    /// Identifier of the device the stream is currently bound to. `None` means
    /// the engine follows the system default rather than a pinned choice.
    pub current_device: Option<String>,
}

/// One selectable output device, with the music rates it actually supports.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEntry {
    /// Stable-enough identifier: the device name. On Android this is the
    /// `AudioDeviceInfo` product name; on desktop it is the cpal device name.
    /// `getProductName` can return the same string for the built-in speaker and
    /// a wired headset, so when a name repeats we append `#n` to make the id
    /// unique (see `enumerate_android_devices`).
    pub id: String,
    /// Human-readable label (currently the same as `id`).
    pub name: String,
    /// Music sample rates this device can take, after the software-endpoint
    /// guard described in `device_info`.
    pub supported_rates: Vec<u32>,
    /// `AudioDeviceInfo.getType()` value on Android; `0` on platforms where the
    /// backend does not expose a device type. Lets the UI tag a row as
    /// headphones / USB / Bluetooth / built-in speaker.
    pub device_type: u32,
}

/// The sample rates worth offering in the quality picker: the standard music
/// and HD rates. cpal enumerates plenty more (8 kHz … 64 kHz on Android), but
/// nothing musical ever plays at those, so they are left out.
const STANDARD_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

/// Raw min/max sample-rate ranges advertised by the default output device.
/// Real hardware reports a sane range (or discrete rates on Android), while the
/// Linux ALSA/PipeWire/Pulse *plugin* devices claim an absurd `1 … 384000`
/// (Pulse: `1 … 768000`) for every channel and format. Read-only; safe to call
/// from any thread.
pub fn device_ranges() -> Vec<(u32, u32)> {
    let mut ranges = Vec::new();
    if let Some(device) = rodio::cpal::default_host().default_output_device() {
        if let Ok(configs) = device.supported_output_configs() {
            for config in configs {
                ranges.push((config.min_sample_rate().0, config.max_sample_rate().0));
            }
        }
    }
    ranges
}

/// Whether the endpoint is a software mixer rather than real hardware. The
/// Linux plugin devices are indistinguishable from hardware through cpal, but
/// their `1 … 384000` claim is a giveaway; their real ceiling is unknowable
/// here, so we must not derive a "device maximum" from them.
fn is_software_endpoint(ranges: &[(u32, u32)]) -> bool {
    ranges
        .iter()
        .any(|(low, high)| *low <= 100 && *high >= 384_000)
}

/// Probe the default output device for the rates it supports. Read-only and
/// safe to call from any thread; `current_rate` is filled by the caller from
/// the engine's live stream.
pub fn device_info() -> DeviceInfo {
    let ranges = device_ranges();
    // A software endpoint's range is a lie, so bound the list to the endpoint's
    // own preferred rate (never below 48 kHz, so 48 kHz files can still play
    // natively). Real hardware is trusted as reported.
    let ceiling = if is_software_endpoint(&ranges) {
        let preferred = rodio::cpal::default_host()
            .default_output_device()
            .and_then(|device| device.default_output_config().ok())
            .map(|config| config.sample_rate().0)
            .unwrap_or(48_000);
        preferred.max(48_000)
    } else {
        u32::MAX
    };
    let supported_rates: Vec<u32> = STANDARD_RATES
        .into_iter()
        .filter(|rate| *rate <= ceiling)
        .filter(|rate| ranges.iter().any(|(low, high)| low <= rate && rate <= high))
        .collect();
    let max_rate = supported_rates.last().copied().unwrap_or(0);
    DeviceInfo {
        current_rate: 0,
        supported_rates,
        max_rate,
        devices: enumerate_devices(),
        current_device: None,
    }
}

/// Enumerate the output devices cpal can see (desktop), with the rates each one
/// supports after the software-endpoint guard. Safe to call from any thread.
/// On Android this defers to [`enumerate_android_devices`], which talks to
/// `AudioManager` directly because cpal's Android backend does no enumeration.
pub fn enumerate_devices() -> Vec<DeviceEntry> {
    #[cfg(target_os = "android")]
    {
        enumerate_android_devices()
    }
    #[cfg(not(target_os = "android"))]
    {
        enumerate_cpal_devices()
    }
}

#[cfg(not(target_os = "android"))]
fn enumerate_cpal_devices() -> Vec<DeviceEntry> {
    let host = rodio::cpal::default_host();
    let mut devices: Vec<DeviceEntry> = Vec::new();
    if let Ok(list) = host.output_devices() {
        for device in list {
            let name = match device.name() {
                Ok(name) => name,
                Err(_) => continue,
            };
            // Skip cpal's hard-coded ALSA pseudo-devices. cpal probes `jack`
            // and `oss` to detect them, and on a host without a running jackd
            // (no socket) or without `/dev/dsp`, the ALSA JACK/OSS plugins dump
            // their own connection errors straight to stderr. Those messages
            // come from the C libraries, so no Rust log filter can silence
            // them; not probing at all is the only clean fix. Real output still
            // happens through `default` (PipeWire/Pulse), and genuine hardware
            // is enumerated separately from the card list below.
            if matches!(name.as_str(), "jack" | "oss") {
                continue;
            }
            let ranges = device
                .supported_output_configs()
                .map(|configs| {
                    configs
                        .map(|config| (config.min_sample_rate().0, config.max_sample_rate().0))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let ceiling = if is_software_endpoint(&ranges) {
                device
                    .default_output_config()
                    .map(|config| config.sample_rate().0)
                    .unwrap_or(48_000)
                    .max(48_000)
            } else {
                u32::MAX
            };
            let supported_rates: Vec<u32> = STANDARD_RATES
                .into_iter()
                .filter(|rate| *rate <= ceiling)
                .filter(|rate| ranges.iter().any(|(low, high)| low <= rate && rate <= high))
                .collect();
            devices.push(DeviceEntry {
                id: name.clone(),
                name,
                supported_rates,
                device_type: 0,
            });
        }
        if let Some(default_name) = host
            .default_output_device()
            .and_then(|device| device.name().ok())
        {
            if let Some(index) = devices.iter().position(|device| device.id == default_name) {
                let default = devices.remove(index);
                devices.insert(0, default);
            }
        }
    }
    devices
}

/// `AudioManager.getDevices()` on Android, read through JNI. cpal's Android
/// backend does not enumerate output devices, and its device names are *not* the
/// `AudioDeviceInfo` product names — so the only reliable way to present a device
/// list and to detect plug/unplug is to ask `AudioManager` ourselves.
///
/// Returns device entries for the playback-relevant output types. Sensible even
/// though we still open the stream through cpal's default device: the list is
/// what the UI shows, and its signature is what `check_device` compares each poll
/// to learn that headphones were plugged in or out.
#[cfg(target_os = "android")]
pub fn enumerate_android_devices() -> Vec<DeviceEntry> {
    use jni::objects::{JObject, JString, JValue};

    // Playback-relevant output types (AudioDeviceInfo constant values).
    const TYPES: &[i32] = &[
        2,  // TYPE_BUILTIN_SPEAKER
        3,  // TYPE_WIRED_HEADSET
        4,  // TYPE_WIRED_HEADPHONES
        8,  // TYPE_BLUETOOTH_A2DP
        11, // TYPE_USB_DEVICE
        22, // TYPE_USB_HEADSET
    ];

    let vm = match crate::platform::android::java_vm() {
        Some(vm) => vm,
        None => return Vec::new(),
    };
    let mut env = match vm.attach_current_thread() {
        Ok(env) => env,
        Err(error) => {
            log::warn!("playback: android device enum attach failed: {error}");
            return Vec::new();
        }
    };
    let application = match crate::platform::android::application_jobject() {
        Some(object) => object,
        None => return Vec::new(),
    };

    // Context.AUDIO_SERVICE == "audio"
    let service_name = match env.new_string("audio") {
        Ok(string) => JObject::from(string),
        Err(_) => return Vec::new(),
    };
    let audio_manager = match env
        .call_method(
            &application,
            "getSystemService",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[JValue::Object(&service_name)],
        )
        .and_then(|value| value.l())
    {
        Ok(object) => object,
        Err(error) => {
            log::warn!("playback: android getSystemService(audio) failed: {error}");
            return Vec::new();
        }
    };

    // AudioManager.GET_DEVICES_OUTPUTS == 2
    let devices_obj = match env
        .call_method(
            &audio_manager,
            "getDevices",
            "(I)[Landroid/media/AudioDeviceInfo;",
            &[JValue::Int(2)],
        )
        .and_then(|value| value.l())
    {
        Ok(object) => object,
        Err(error) => {
            log::warn!("playback: android AudioManager.getDevices failed: {error}");
            return Vec::new();
        }
    };
    // The returned `AudioDeviceInfo[]` is a `JObjectArray`, not a bare `JObject`.
    let devices_array = unsafe { jni::objects::JObjectArray::from_raw(devices_obj.as_raw()) };

    let len = match env.get_array_length(&devices_array) {
        Ok(len) => len,
        Err(_) => 0,
    };
    let mut out = Vec::new();
    for index in 0..len {
        let device = match env.get_object_array_element(&devices_array, index) {
            Ok(device) => device,
            Err(_) => continue,
        };
        let type_ = match env
            .call_method(&device, "getType", "()I", &[])
            .and_then(|value| value.i())
        {
            Ok(type_) => type_,
            Err(_) => continue,
        };
        if !TYPES.contains(&type_) {
            continue;
        }
        // `getProductName` returns a `CharSequence`; convert it to a `String`
        // (toString) before reading it as a JNI string.
        let name_obj = match env
            .call_method(&device, "getProductName", "()Ljava/lang/CharSequence;", &[])
            .and_then(|value| value.l())
        {
            Ok(object) => object,
            Err(_) => JObject::null(),
        };
        let name = if name_obj.as_raw().is_null() {
            format!("type-{type_}")
        } else {
            let name_str = match env
                .call_method(&name_obj, "toString", "()Ljava/lang/String;", &[])
                .and_then(|value| value.l())
            {
                Ok(string) => string,
                Err(_) => JObject::null(),
            };
            if name_str.as_raw().is_null() {
                format!("type-{type_}")
            } else {
                env.get_string(&JString::from(name_str))
                    .map(|string| string.into())
                    .unwrap_or_else(|_| format!("type-{type_}"))
            }
        };
        out.push(DeviceEntry {
            id: name.clone(),
            name,
            supported_rates: Vec::new(),
            device_type: type_ as u32,
        });
    }
    // `getProductName` can return the same string for the built-in speaker and
    // a wired headset (both report "Welkin" or similar), which would make two
    // rows collapse into one id and the picker ambiguous. Disambiguate by type.
    let mut used: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for device in &mut out {
        if let Some(n) = used.get_mut(&device.name) {
            *n += 1;
            device.id = format!("{}#{}", device.name, *n);
        } else {
            used.insert(device.name.clone(), 1);
            device.id = device.name.clone();
        }
    }
    out.sort_by_key(|device| (device.device_type, device.name.clone()));
    out
}

/// A canonical, order-independent signature of the current output-device list,
/// used by [`Worker::check_device`] to detect plug/unplug without a native
/// event. On Android it is the `AudioManager` list; on desktop it is the single
/// cpal default device name. Empty when enumeration is unavailable.
///
/// On desktop this deliberately reads only the default device instead of
/// running the full [`enumerate_devices`] walk: that walk opens every
/// pseudo-device, which is both wasteful and noisy (see `enumerate_cpal_devices`),
/// and it runs on every `check_device` poll. The default device name is the
/// signal that actually changes when the OS reroutes output, so it is enough
/// to detect a plug/unplug.
#[cfg(target_os = "android")]
fn device_signature() -> String {
    let mut ids: Vec<String> = enumerate_devices()
        .into_iter()
        .map(|device| format!("{}:{}", device.device_type, device.id))
        .collect();
    ids.sort();
    ids.join("|")
}

#[cfg(not(target_os = "android"))]
fn device_signature() -> String {
    rodio::cpal::default_host()
        .default_output_device()
        .and_then(|device| device.name().ok())
        .unwrap_or_default()
}

/// Output device ids used to tell a disconnected default device from a newly
/// attached one on desktop.
///
/// [`device_signature`] is cheap but collapses the desktop list to the default
/// name. This helper returns the enumerated names as a set: the previous
/// default name missing from it means that endpoint was unplugged, which is the
/// signal to pause instead of continuing on the built-in speaker. Android uses
/// `ACTION_AUDIO_BECOMING_NOISY` instead, because `AudioManager` exposes the
/// connected list rather than the active route.
#[cfg(not(target_os = "android"))]
fn output_device_ids() -> Vec<String> {
    rodio::cpal::default_host()
        .output_devices()
        .map(|devices| {
            devices
                .into_iter()
                .filter_map(|device| device.name().ok())
                // Match `enumerate_cpal_devices`: these are ALSA pseudo
                // devices, not something the user can unplug.
                .filter(|name| !matches!(name.as_str(), "jack" | "oss"))
                .collect()
        })
        .unwrap_or_default()
}

/// The rate to open the output stream at before a track is loaded. cpal's ALSA
/// default is hard-coded to prefer 44.1 kHz whenever the range allows it, so
/// we don't hand the stream to cpal unmodified: prefer 48 kHz — the modern
/// hardware standard — then 44.1 kHz, then the highest on offer, then cpal's
/// own default as a last resort.
fn default_output_rate() -> u32 {
    let supported = device_info().supported_rates;
    if supported.contains(&48_000) {
        return 48_000;
    }
    if supported.contains(&44_100) {
        return 44_100;
    }
    if let Some(rate) = supported.last() {
        return *rate;
    }
    rodio::cpal::default_host()
        .default_output_device()
        .and_then(|device| device.default_output_config().ok())
        .map(|config| config.sample_rate().0)
        .unwrap_or(48_000)
}

/// Number of effect slots kept in [`Shared`], in processing order:
/// delay, echo, chorus, flanger, reverb.
const FX_SLOT_COUNT: usize = 5;

/// One effect's parameters: an on/off flag plus three `f32` slots whose meaning
/// depends on the effect. Grouping them keeps the shared state compact and lets
/// the snapshot be read in one pass per block.
#[derive(Default)]
struct FxSlot {
    enabled: AtomicBool,
    a: AtomicU32,
    b: AtomicU32,
    c: AtomicU32,
}

impl FxSlot {
    fn set(&self, enabled: bool, a: f32, b: f32, c: f32) {
        self.a.store(a.to_bits(), Ordering::Relaxed);
        self.b.store(b.to_bits(), Ordering::Relaxed);
        self.c.store(c.to_bits(), Ordering::Relaxed);
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    fn read(&self) -> (bool, f32, f32, f32) {
        (
            self.enabled.load(Ordering::Relaxed),
            f32::from_bits(self.a.load(Ordering::Relaxed)),
            f32::from_bits(self.b.load(Ordering::Relaxed)),
            f32::from_bits(self.c.load(Ordering::Relaxed)),
        )
    }
}

/// Lock-light state shared between the worker and the command/event threads.
pub struct Shared {
    /// Bumped on every load/seek/stop; a stale `RingSource` ends itself.
    generation: AtomicU64,
    /// Generation-local counters actually updated by the output callback.
    progress: Mutex<Arc<Progress>>,
    /// Times the output callback ran dry while a track was loading/playing.
    underruns: AtomicU64,
    /// Set by the output stream's error callback. The worker consumes it,
    /// reopens the stream and fresh-mounts the current track.
    stream_error: AtomicBool,
    channels: AtomicU32,
    sample_rate: AtomicU32,
    /// The loaded file's native rate, before the work-rate cap. 0 when idle.
    native_rate: AtomicU32,
    /// The rate the output stream is currently opened at, for the quality UI.
    device_rate: AtomicU32,
    duration_ms: AtomicU64,
    transport: AtomicU8,
    worker_started: AtomicBool,
    muted: AtomicBool,
    /// Volume as `f32` bits, `0.0..=1.0`.
    volume: AtomicU32,
    /// Graphic-EQ master switch. Off means the audio path is untouched.
    eq_enabled: AtomicBool,
    /// Twelve band gains in dB as `f32` bits.
    eq_gains: [AtomicU32; BAND_COUNT],
    /// Pre-amp in dB as `f32` bits; negative values leave headroom for boosts.
    eq_preamp: AtomicU32,
    /// Look-ahead limiter master switch.
    limiter_enabled: AtomicBool,
    /// Limiter threshold in dBFS as `f32` bits.
    limiter_threshold_db: AtomicU32,
    /// Limiter release time in milliseconds as `f32` bits.
    limiter_release_ms: AtomicU32,
    /// Limiter look-ahead in milliseconds as `f32` bits.
    limiter_lookahead_ms: AtomicU32,
    /// Bumped on seek / track change / stream rebuild so every deck drops its
    /// look-ahead buffer and gain envelope instead of replaying old audio.
    limiter_epoch: AtomicU64,
    /// Peak that reached / left the limiter since the event thread last read it.
    limiter_input_peak: AtomicU32,
    limiter_output_peak: AtomicU32,
    /// Current gain reduction in dB as `f32` bits (0 or negative).
    limiter_gain_db: AtomicU32,
    /// Effect settings, snapshotted once per state block on the audio thread.
    fx: [FxSlot; FX_SLOT_COUNT],
    /// Extra gain for the smart-transition envelope, as `f32` bits. It is
    /// multiplied with the user volume so a fade never mutates the saved volume.
    transition_gain: AtomicU32,
    /// Output frames consumed by the active deck since the stream opened. Used
    /// as the shared clock for an overlapping crossfade so both decks follow the
    /// exact same envelope, regardless of their own sample rates.
    fade_clock: AtomicU64,
    /// Clock value where the current crossfade started, and its length in output
    /// frames at the active work rate.
    fade_start_frame: AtomicU64,
    fade_frames: AtomicU64,
    /// True while two decks are mixed by the crossfade envelope.
    fade_active: AtomicBool,
    /// Linear loudness compensation for the incoming deck during a fade, as
    /// `f32` bits. It is eased back to 1.0 as the fade completes so the new
    /// track keeps its own master level after handover.
    fade_gain_in: AtomicU32,
    /// Normalised handoff point of the running fade, as `f32` bits. Before it
    /// the outgoing deck is held at full level.
    fade_handoff: AtomicU32,
    /// FadeShape discriminant, shared with the real-time audio callback.
    fade_technique: AtomicU8,
    /// Extra tempo multiplier for the audible deck, as `f32` bits. It carries
    /// the beat-match correction after handover and is ramped back to 1.0.
    deck_tempo: AtomicU32,
    /// Set by the outgoing deck once the envelope reaches the end (or it hits
    /// EOF); the worker then promotes the incoming deck.
    fade_done: AtomicBool,
    /// True while the incoming deck is underrunning during a fade. The envelope
    /// clock pauses so the outgoing deck is not faded into silence while the
    /// incoming one has no audio to replace it.
    fade_starved: AtomicBool,
    /// Post-gain mean square (RMS²) of each deck over its last state block, as
    /// `f32` bits. Both decks read this to keep the summed crossfade bus's
    /// power under the ceiling without attenuating the whole overlap.
    deck_power: [AtomicU32; 2],
    /// Which deck is audible: 0 = the regular deck, 1 = the crossfade incoming
    /// deck. After promotion this stays 1 and the old deck leaves the mixer.
    active_deck: AtomicU8,
    /// Deck that is fading out during a crossfade. Kept separate from
    /// `active_deck` so the handover can flip `active_deck` before clearing
    /// `fade_active` without the two decks briefly swapping gains.
    fade_from_deck: AtomicU8,
    /// Crossfade preparation/handover state (see [`CrossfadeState`]).
    crossfade_state: AtomicU8,
    /// Playback-rate multiplier as `f32` bits (`1.0` = unchanged).
    tempo: AtomicU32,
    failure: Mutex<Option<ErrorInfo>>,
    /// `(source_id, path)` of the loaded track, for cache progress reporting.
    location: Mutex<Option<(String, String)>>,
    /// Playback-rate segments, mapping played output samples to source seconds.
    /// A new entry is recorded whenever the tempo changes so the playhead stays
    /// continuous even though the stretcher only ever sees constant-rate runs.
    segments: Mutex<VecDeque<Segment>>,
    /// Peak amplitudes written by the realtime output callback. Each slot is an
    /// atomic bit pattern so the callback never takes a lock or allocates.
    waveform: [AtomicU32; WAVEFORM_SLOTS],
    waveform_sequence: AtomicU64,
    spectrum: [AtomicU32; SPECTRUM_SIZE],
    spectrum_sequence: AtomicU64,
    /// Requested seek target (seconds as `f64` bits) while a seek is in flight.
    /// The event thread reports this instead of the decoder's stale playhead.
    seek_preview: Mutex<Option<f64>>,
    /// The application handle, for emitting playback-context events from the
    /// shared state (the queue lives outside the engine but needs to notify).
    app: Mutex<Option<AppHandle>>,
}

/// One constant-tempo run of playback. `out` is an interleaved output-sample
/// index; `pos_secs` is the source position at that index.
#[derive(Clone, Copy)]
struct Segment {
    out: u64,
    pos_secs: f64,
    tempo: f32,
}

/// Smoothstep return from a beat-match multiplier to natural tempo.
///
/// `start` and `frames` are interleaved output samples, matching
/// [`Progress::frames`], so the ramp freezes while the transport is paused.
#[derive(Clone, Copy)]
struct TempoRamp {
    from: f32,
    to: f32,
    start: u64,
    frames: u64,
    /// Last value written to [`Shared::deck_tempo`], so the ramp does not touch
    /// the stretcher on every worker iteration.
    last: f32,
}

/// Each source owns its counters. An in-flight old callback cannot update the
/// playhead or ended flag belonging to a newly installed source.
#[derive(Default)]
struct Progress {
    frames: AtomicU64,
    ended: AtomicBool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Transport {
    Idle,
    Loading,
    Paused,
    Playing,
    Failed,
}

impl Shared {
    fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            progress: Mutex::new(Arc::new(Progress::default())),
            underruns: AtomicU64::new(0),
            stream_error: AtomicBool::new(false),
            channels: AtomicU32::new(2),
            sample_rate: AtomicU32::new(44_100),
            native_rate: AtomicU32::new(0),
            device_rate: AtomicU32::new(0),
            duration_ms: AtomicU64::new(0),
            transport: AtomicU8::new(Transport::Idle as u8),
            worker_started: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            volume: AtomicU32::new(1.0f32.to_bits()),
            eq_enabled: AtomicBool::new(false),
            eq_gains: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
            eq_preamp: AtomicU32::new(0.0f32.to_bits()),
            limiter_enabled: AtomicBool::new(true),
            limiter_threshold_db: AtomicU32::new((-1.0f32).to_bits()),
            limiter_release_ms: AtomicU32::new(80.0f32.to_bits()),
            limiter_lookahead_ms: AtomicU32::new(5.0f32.to_bits()),
            limiter_epoch: AtomicU64::new(0),
            limiter_input_peak: AtomicU32::new(0),
            limiter_output_peak: AtomicU32::new(0),
            limiter_gain_db: AtomicU32::new(0.0f32.to_bits()),
            fx: std::array::from_fn(|_| FxSlot::default()),
            transition_gain: AtomicU32::new(1.0f32.to_bits()),
            fade_clock: AtomicU64::new(0),
            fade_start_frame: AtomicU64::new(0),
            fade_frames: AtomicU64::new(1),
            fade_active: AtomicBool::new(false),
            fade_gain_in: AtomicU32::new(1.0f32.to_bits()),
            fade_handoff: AtomicU32::new(DEFAULT_HANDOFF.to_bits()),
            fade_technique: AtomicU8::new(0),
            deck_tempo: AtomicU32::new(1.0f32.to_bits()),
            fade_done: AtomicBool::new(false),
            fade_starved: AtomicBool::new(false),
            deck_power: std::array::from_fn(|_| AtomicU32::new(0.0f32.to_bits())),
            active_deck: AtomicU8::new(0),
            fade_from_deck: AtomicU8::new(0),
            crossfade_state: AtomicU8::new(CrossfadeState::None as u8),
            tempo: AtomicU32::new(1.0f32.to_bits()),
            failure: Mutex::new(None),
            location: Mutex::new(None),
            segments: Mutex::new(VecDeque::new()),
            waveform: std::array::from_fn(|_| AtomicU32::new(0)),
            waveform_sequence: AtomicU64::new(0),
            spectrum: std::array::from_fn(|_| AtomicU32::new(0)),
            spectrum_sequence: AtomicU64::new(0),
            seek_preview: Mutex::new(None),
            app: Mutex::new(None),
        }
    }

    /// Stash the app handle so the shared state can emit `playback:changed`.
    pub fn set_app(&self, app: AppHandle) {
        *self.app.lock().unwrap_or_else(|error| error.into_inner()) = Some(app);
    }

    /// The application handle, if it has been set.
    pub fn app_handle(&self) -> Option<AppHandle> {
        self.app
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Whether the engine currently holds `(source_id, path)` as the loaded
    /// track. Used by the playback context to decide between resuming and
    /// reloading, so a `play` on an already-loaded track does not reload it.
    pub fn is_loaded(&self, source_id: &str, path: &str) -> bool {
        let location = self
            .location
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        matches!(location.as_ref(), Some((loaded_source, loaded_path))
            if loaded_source == source_id && loaded_path == path)
    }

    /// Report a seek target while the decoder is still being repositioned, so
    /// state events do not keep publishing the previous playhead.
    fn announce_seek(&self, target_secs: f64) {
        *self
            .seek_preview
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(target_secs);
    }

    /// Drop the seek preview once the decoder actually sits at the target.
    fn clear_seek_preview(&self) {
        *self
            .seek_preview
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }

    /// Requested playback state: a track is loaded and not paused.
    pub fn is_paused(&self) -> bool {
        self.transport.load(Ordering::Relaxed) != Transport::Playing as u8
    }

    /// Authoritative "is audio currently sounding" used by the desktop-lyric tick
    /// driver: loaded, not paused, and not past the end.
    pub fn is_playing(&self) -> bool {
        let transport = self.transport.load(Ordering::Relaxed);
        transport == Transport::Playing as u8 && !self.has_ended()
    }

    /// Current playhead in milliseconds. Public so other subsystems (the desktop
    /// lyric tick driver) can read the engine's authoritative position without
    /// going through the webview.
    pub fn position_ms(&self) -> f64 {
        // While a seek is being applied, report where the user asked to go rather
        // than the decoder's not-yet-updated playhead.
        if let Some(target) = *self
            .seek_preview
            .lock()
            .unwrap_or_else(|error| error.into_inner())
        {
            return target * 1000.0;
        }
        self.position_secs() * 1000.0
    }

    /// Source playback rate (the user's speed setting). Consumers that
    /// extrapolate the playhead between engine snapshots use this so the
    /// displayed position advances at the same rate as the audio.
    pub fn playback_rate(&self) -> f64 {
        self.tempo() as f64
    }

    /// Live output stream rate, for the quality UI.
    pub fn device_rate(&self) -> u32 {
        self.device_rate.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        // Play/Pause cannot turn an empty or failed engine into a loaded one.
        let _ = self
            .transport
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |state| {
                if state == Transport::Playing as u8 || state == Transport::Paused as u8 {
                    Some(if paused {
                        Transport::Paused as u8
                    } else {
                        Transport::Playing as u8
                    })
                } else {
                    None
                }
            });
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    /// Set the output volume from a percentage (0-100).
    pub fn set_volume_percent(&self, percent: f64) {
        let value = if percent.is_finite() {
            (percent / 100.0).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        self.volume.store(value.to_bits(), Ordering::Relaxed);
    }

    /// Current output volume as a percentage (0-100).
    pub fn volume_percent(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed)) * 100.0
    }

    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    /// Replace the graphic-equaliser settings.
    ///
    /// Values are clamped to the ranges the DSP accepts so a malformed call
    /// cannot destabilise the realtime filters. The audio thread reads the
    /// atomics once per state block; no queueing or locking is involved.
    pub fn set_equalizer(&self, enabled: bool, gains: &[f32], preamp_db: f32) {
        for (slot, value) in self.eq_gains.iter().zip(gains.iter()) {
            let gain = if value.is_finite() {
                value.clamp(-MAX_GAIN_DB, MAX_GAIN_DB)
            } else {
                0.0
            };
            slot.store(gain.to_bits(), Ordering::Relaxed);
        }
        let preamp = if preamp_db.is_finite() {
            preamp_db.clamp(MIN_PREAMP_DB, MAX_PREAMP_DB)
        } else {
            0.0
        };
        self.eq_preamp.store(preamp.to_bits(), Ordering::Relaxed);
        self.eq_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Snapshot of the equaliser, used to resync a reloaded webview.
    pub fn equalizer(&self) -> EqualizerState {
        EqualizerState {
            enabled: self.eq_enabled.load(Ordering::Relaxed),
            gains: self
                .eq_gains
                .iter()
                .map(|slot| f32::from_bits(slot.load(Ordering::Relaxed)))
                .collect(),
            preamp: f32::from_bits(self.eq_preamp.load(Ordering::Relaxed)),
        }
    }

    /// Copy of the equaliser parameters for the audio thread.
    fn equalizer_params(&self) -> (bool, [f32; BAND_COUNT], f32) {
        let gains = std::array::from_fn(|index| {
            f32::from_bits(self.eq_gains[index].load(Ordering::Relaxed))
        });
        (
            self.eq_enabled.load(Ordering::Relaxed),
            gains,
            f32::from_bits(self.eq_preamp.load(Ordering::Relaxed)),
        )
    }

    /// Replace the look-ahead limiter settings. The DSP clamps again on the
    /// audio thread, but values are sanitized here so the stored snapshot the
    /// UI reads back is always valid too.
    pub fn set_limiter(&self, settings: LimiterSettings) {
        let settings = settings.sanitized();
        self.limiter_threshold_db
            .store(settings.threshold_db.to_bits(), Ordering::Relaxed);
        self.limiter_release_ms
            .store(settings.release_ms.to_bits(), Ordering::Relaxed);
        self.limiter_lookahead_ms
            .store(settings.lookahead_ms.to_bits(), Ordering::Relaxed);
        self.limiter_enabled
            .store(settings.enabled, Ordering::Relaxed);
    }

    /// Snapshot of the limiter, used to resync a reloaded webview.
    pub fn limiter(&self) -> LimiterSettings {
        LimiterSettings {
            enabled: self.limiter_enabled.load(Ordering::Relaxed),
            threshold_db: f32::from_bits(self.limiter_threshold_db.load(Ordering::Relaxed)),
            release_ms: f32::from_bits(self.limiter_release_ms.load(Ordering::Relaxed)),
            lookahead_ms: f32::from_bits(self.limiter_lookahead_ms.load(Ordering::Relaxed)),
        }
    }

    /// Copy of the limiter parameters for the audio thread.
    fn limiter_params(&self) -> LimiterSettings {
        self.limiter()
    }

    /// Drop every deck's look-ahead buffer after a transport discontinuity.
    pub fn bump_limiter_epoch(&self) {
        self.limiter_epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// Publish the hottest limiter peak of either deck. `fetch_max` over the
    /// bit patterns is a numeric max because IEEE-754 orders non-negative
    /// floats that way.
    fn publish_limiter_meter(&self, input: f32, output: f32, gain_db: f32) {
        let input = if input.is_finite() {
            input.max(0.0)
        } else {
            0.0
        };
        let output = if output.is_finite() {
            output.max(0.0)
        } else {
            0.0
        };
        self.limiter_input_peak
            .fetch_max(input.to_bits(), Ordering::Relaxed);
        self.limiter_output_peak
            .fetch_max(output.to_bits(), Ordering::Relaxed);
        let gain_db = if gain_db.is_finite() {
            gain_db.clamp(-60.0, 0.0)
        } else {
            0.0
        };
        self.limiter_gain_db
            .store(gain_db.to_bits(), Ordering::Relaxed);
    }

    /// Consume the meter for one `audio:limiter` tick.
    pub fn take_limiter_meter(&self) -> LimiterMeter {
        LimiterMeter {
            input_peak: f32::from_bits(self.limiter_input_peak.swap(0, Ordering::AcqRel)),
            output_peak: f32::from_bits(self.limiter_output_peak.swap(0, Ordering::AcqRel)),
            gain_reduction_db: f32::from_bits(self.limiter_gain_db.load(Ordering::Relaxed)),
        }
    }

    /// Current limiter epoch; a deck resets when it differs from its snapshot.
    fn limiter_epoch(&self) -> u64 {
        self.limiter_epoch.load(Ordering::Acquire)
    }

    /// Replace the effect settings. Values are clamped here so the atomics only
    /// ever hold numbers the DSP can run stably.
    pub fn set_effects(&self, settings: EffectsSettings) {
        let settings = settings.sanitized();
        let delay = settings.delay;
        self.fx[0].set(delay.enabled, delay.time_ms, 0.0, delay.mix);
        let echo = settings.echo;
        self.fx[1].set(echo.enabled, echo.time_ms, echo.feedback, echo.mix);
        let chorus = settings.chorus;
        self.fx[2].set(chorus.enabled, chorus.depth, 0.0, chorus.mix);
        let flanger = settings.flanger;
        self.fx[3].set(
            flanger.enabled,
            flanger.depth,
            flanger.feedback,
            flanger.mix,
        );
        let reverb = settings.reverb;
        self.fx[4].set(reverb.enabled, reverb.size, reverb.damping, reverb.mix);
    }

    /// Snapshot of the effects box, used to resync a reloaded webview and to
    /// feed each state block on the audio thread.
    pub fn effects(&self) -> EffectsSettings {
        let mut settings = EffectsSettings::default();
        let (enabled, a, _, mix) = self.fx[0].read();
        settings.delay.enabled = enabled;
        settings.delay.time_ms = a;
        settings.delay.mix = mix;
        let (enabled, a, b, mix) = self.fx[1].read();
        settings.echo.enabled = enabled;
        settings.echo.time_ms = a;
        settings.echo.feedback = b;
        settings.echo.mix = mix;
        let (enabled, depth, _, mix) = self.fx[2].read();
        settings.chorus.enabled = enabled;
        settings.chorus.depth = depth;
        settings.chorus.mix = mix;
        let (enabled, depth, feedback, mix) = self.fx[3].read();
        settings.flanger.enabled = enabled;
        settings.flanger.depth = depth;
        settings.flanger.feedback = feedback;
        settings.flanger.mix = mix;
        let (enabled, size, damping, mix) = self.fx[4].read();
        settings.reverb.enabled = enabled;
        settings.reverb.size = size;
        settings.reverb.damping = damping;
        settings.reverb.mix = mix;
        settings
    }

    /// Set the smart-transition gain envelope (0.0–1.0).
    ///
    /// This is kept separate from the user volume so fading never changes the
    /// saved volume or the value shown by the UI.
    pub fn set_transition_gain(&self, gain: f32) {
        let value = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.transition_gain
            .store(value.to_bits(), Ordering::Relaxed);
    }

    /// Current smart-transition gain.
    pub fn transition_gain(&self) -> f32 {
        f32::from_bits(self.transition_gain.load(Ordering::Relaxed))
    }

    /// Clear the per-deck power meters when a crossfade starts or is torn down,
    /// so a stale loud block cannot pull the next fade down.
    fn reset_deck_power(&self) {
        for power in &self.deck_power {
            power.store(0.0f32.to_bits(), Ordering::Relaxed);
        }
    }

    /// Current overlapping-crossfade state.
    pub fn crossfade_state(&self) -> CrossfadeState {
        CrossfadeState::from_u8(self.crossfade_state.load(Ordering::Acquire))
    }

    fn set_crossfade_state(&self, state: CrossfadeState) {
        self.crossfade_state.store(state as u8, Ordering::Release);
    }

    /// Consume a terminal crossfade state (`Done`/`Failed`) exactly once.
    /// Returns true when this caller observed and cleared it.
    pub fn take_crossfade_state(&self, expected: CrossfadeState) -> bool {
        self.crossfade_state
            .compare_exchange(
                expected as u8,
                CrossfadeState::None as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// Normalised handoff of the running fade, clamped so the post-handoff
    /// fade and the bass swap always have room to complete.
    fn fade_handoff(&self) -> f32 {
        let value = f32::from_bits(self.fade_handoff.load(Ordering::Relaxed));
        if value.is_finite() {
            value.clamp(0.2, 0.9)
        } else {
            DEFAULT_HANDOFF
        }
    }

    fn filter_cut(&self) -> bool {
        self.fade_technique.load(Ordering::Relaxed) == FadeShape::Filter as u8
    }

    fn set_fade_shape(&self, handoff: f32, shape: FadeShape) {
        let handoff = if handoff.is_finite() {
            handoff.clamp(0.2, 0.9)
        } else {
            DEFAULT_HANDOFF
        };
        self.fade_handoff
            .store(handoff.to_bits(), Ordering::Release);
        self.fade_technique.store(shape as u8, Ordering::Release);
    }

    /// Extra tempo multiplier for the audible deck (the post-handover ramp).
    fn deck_tempo(&self) -> f32 {
        let value = f32::from_bits(self.deck_tempo.load(Ordering::Relaxed));
        if value.is_finite() && value > 0.0 {
            value
        } else {
            1.0
        }
    }

    fn set_deck_tempo(&self, rate: f32) {
        let value = if rate.is_finite() && rate > 0.0 {
            rate.clamp(wsola::MIN_TEMPO, wsola::MAX_TEMPO)
        } else {
            1.0
        };
        self.deck_tempo.store(value.to_bits(), Ordering::Release);
    }

    /// Gain for one deck during an overlapping crossfade.
    ///
    /// The outgoing deck is held at full level until the plan's `handoff`
    /// point: a beat-aligned mix still sounds abrupt when the EQ starts
    /// dismantling the old track a quarter into the overlap. The incoming deck
    /// sits at [`INCOMING_HOLD_GAIN`] under it, then the two cross over on an
    /// equal-power curve that ends exactly at the handover.
    ///
    /// The clock is advanced by the currently active deck only, so pausing the
    /// transport freezes the envelope instead of skipping it.
    fn deck_gain(&self, deck: u8) -> f32 {
        if !self.fade_active.load(Ordering::Relaxed) {
            return if deck == self.active_deck.load(Ordering::Relaxed) {
                1.0
            } else {
                0.0
            };
        }
        let from = self.fade_from_deck.load(Ordering::Relaxed);
        let clock = self.fade_clock.load(Ordering::Relaxed);
        let start = self.fade_start_frame.load(Ordering::Relaxed);
        let frames = self.fade_frames.load(Ordering::Relaxed).max(1);
        let t = (clock.saturating_sub(start) as f32 / frames as f32).clamp(0.0, 1.0);
        // Ease the loudness compensation out as the fade completes: the
        // incoming deck is matched to the outgoing one during the overlap and
        // settles back to its own level at handover.
        let target = f32::from_bits(self.fade_gain_in.load(Ordering::Relaxed));
        let comp = 1.0 + (target - 1.0) * (1.0 - t);

        if self.fade_technique.load(Ordering::Relaxed) == FadeShape::Natural as u8 {
            let angle = t * std::f32::consts::FRAC_PI_2;
            return if deck == from {
                angle.cos()
            } else {
                angle.sin() * comp
            };
        }
        if self.filter_cut() {
            // The high-pass sweep already removes the outgoing body, so the
            // gains only need to keep the handover click-free.
            if deck == from {
                if t <= FILTER_CUT_FADE_START {
                    1.0
                } else {
                    ((t - FILTER_CUT_FADE_START) / (1.0 - FILTER_CUT_FADE_START)
                        * std::f32::consts::FRAC_PI_2)
                        .cos()
                }
            } else if t <= FILTER_CUT_ENTER {
                0.0
            } else {
                (((t - FILTER_CUT_ENTER) / (1.0 - FILTER_CUT_ENTER) * std::f32::consts::FRAC_PI_2)
                    .sin()
                    * comp)
                    .clamp(0.0, 2.0)
            }
        } else {
            let handoff = self.fade_handoff();
            if deck == from {
                if t <= handoff {
                    1.0
                } else {
                    ((t - handoff) / (1.0 - handoff) * std::f32::consts::FRAC_PI_2).cos()
                }
            } else {
                let level = if t <= handoff {
                    INCOMING_HOLD_GAIN * (t / handoff * std::f32::consts::FRAC_PI_2).sin()
                } else {
                    INCOMING_HOLD_GAIN
                        + (1.0 - INCOMING_HOLD_GAIN)
                            * ((t - handoff) / (1.0 - handoff) * std::f32::consts::FRAC_PI_2).sin()
                };
                (level * comp).clamp(0.0, 2.0)
            }
        }
    }

    /// Band gains (low, mid, high) in dB for one deck during a crossfade.
    ///
    /// Both decks keep the envelope above, but the bands are handed over at the
    /// plan's handoff point. Up to the handoff the outgoing deck is untouched
    /// and the incoming one has its low end cut, so the overlap never carries
    /// two kicks or two basslines. At the handoff the bass swaps in a short
    /// window and the outgoing presence is carved away as it fades.
    ///
    /// Outside a fade every band is at 0 dB (exactly unity, so `RingSource`
    /// skips the filters entirely). The `filterCut` technique is handled by
    /// the high-pass sweep instead and leaves these bands neutral.
    fn deck_eq_db(&self, deck: u8) -> (f32, f32, f32) {
        if !self.fade_active.load(Ordering::Relaxed)
            || self.fade_technique.load(Ordering::Relaxed) != FadeShape::Beat as u8
        {
            return (0.0, 0.0, 0.0);
        }
        let from = self.fade_from_deck.load(Ordering::Relaxed);
        let clock = self.fade_clock.load(Ordering::Relaxed);
        let start = self.fade_start_frame.load(Ordering::Relaxed);
        let frames = self.fade_frames.load(Ordering::Relaxed).max(1);
        let t = (clock.saturating_sub(start) as f32 / frames as f32).clamp(0.0, 1.0);
        let handoff = self.fade_handoff();
        let low = if deck == from {
            BASS_CUT_DB * swap_progress(t, handoff, handoff + BASS_SWAP_WIDTH)
        } else {
            BASS_CUT_DB * (1.0 - swap_progress(t, handoff, handoff + BASS_SWAP_WIDTH))
        };
        let (mid, high) = if deck == from {
            let carved = swap_progress(t, handoff, (handoff + PRESENCE_CARVE_WIDTH).min(1.0));
            (MID_CUT_DB * carved, HIGH_CUT_DB * carved)
        } else {
            // Starts fully dipped while the deck is still silent, then opens
            // before it becomes audible.
            let dipped = 1.0 - swap_progress(t, 0.0, PRESENCE_IN_WIDTH);
            (MID_CUT_DB * dipped, HIGH_CUT_DB * dipped)
        };
        (low, mid, high)
    }

    /// High-pass cutoff (Hz) for the `filterCut` technique. `20` bypasses it.
    fn deck_highpass_hz(&self, deck: u8) -> f32 {
        if !self.fade_active.load(Ordering::Relaxed) || !self.filter_cut() {
            return 20.0;
        }
        if deck != self.fade_from_deck.load(Ordering::Relaxed) {
            return 20.0;
        }
        let clock = self.fade_clock.load(Ordering::Relaxed);
        let start = self.fade_start_frame.load(Ordering::Relaxed);
        let frames = self.fade_frames.load(Ordering::Relaxed).max(1);
        let t = (clock.saturating_sub(start) as f32 / frames as f32).clamp(0.0, 1.0);
        FILTER_CUT_START_HZ * (FILTER_CUT_END_HZ / FILTER_CUT_START_HZ).powf(t)
    }

    /// Bass-shelf gain (dB) for one deck during a crossfade. Kept as a named
    /// accessor for the bass-swap tests and for callers that only track the low
    /// band.
    #[cfg(test)]
    fn deck_bass_db(&self, deck: u8) -> f32 {
        self.deck_eq_db(deck).0
    }

    /// Whether an overlapping crossfade is currently being mixed.
    fn crossfade_active(&self) -> bool {
        self.fade_active.load(Ordering::Relaxed)
    }

    /// Progress of the live crossfade envelope, `0..=1`.
    ///
    /// Returns `None` when no overlap is running. Read by the context to drive
    /// the UI progress indicator without duplicating the envelope maths.
    pub fn fade_progress(&self) -> Option<f32> {
        if !self.fade_active.load(Ordering::Relaxed) {
            return None;
        }
        let clock = self.fade_clock.load(Ordering::Relaxed);
        let start = self.fade_start_frame.load(Ordering::Relaxed);
        let frames = self.fade_frames.load(Ordering::Relaxed).max(1);
        let progress = clock.saturating_sub(start) as f32 / frames as f32;
        Some(progress.clamp(0.0, 1.0))
    }

    pub fn effective_rate(&self) -> f64 {
        (self.tempo() * self.deck_tempo()).max(0.01) as f64
    }

    pub fn fade_seconds_left(&self) -> f32 {
        let elapsed = self
            .fade_clock
            .load(Ordering::Relaxed)
            .saturating_sub(self.fade_start_frame.load(Ordering::Relaxed));
        let remaining = self
            .fade_frames
            .load(Ordering::Relaxed)
            .saturating_sub(elapsed);
        remaining as f32 / self.sample_rate.load(Ordering::Relaxed).max(1) as f32
    }

    /// Set the playback-rate multiplier, clamped to the range the WSOLA
    /// stretcher supports. A non-finite or non-positive value resets to 1.0.
    pub fn set_tempo(&self, rate: f32) {
        let value = if rate.is_finite() && rate > 0.0 {
            rate.clamp(wsola::MIN_TEMPO, wsola::MAX_TEMPO)
        } else {
            1.0
        };
        self.tempo.store(value.to_bits(), Ordering::Relaxed);
    }

    fn tempo(&self) -> f32 {
        f32::from_bits(self.tempo.load(Ordering::Relaxed))
    }

    fn progress(&self) -> Arc<Progress> {
        self.progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn played(&self) -> u64 {
        self.progress().frames.load(Ordering::Relaxed)
    }

    fn has_ended(&self) -> bool {
        self.progress().ended.load(Ordering::Relaxed)
    }

    fn set_ended(&self, ended: bool) {
        self.progress().ended.store(ended, Ordering::Relaxed);
    }

    /// Source position (seconds) at the played output sample, mapped through the
    /// tempo segments so a rate change never skews the reported position.
    fn position_secs(&self) -> f64 {
        let frames_per_sec = self.frames_per_sec();
        let mut segments = self
            .segments
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let played = self.played();
        // Each expired segment is removed once; no full scan on every tick.
        while segments.get(1).is_some_and(|segment| segment.out <= played) {
            segments.pop_front();
        }
        let Some(segment) = segments.front().copied() else {
            return 0.0;
        };
        segment.pos_secs
            + played.saturating_sub(segment.out) as f64 / frames_per_sec * segment.tempo as f64
    }

    /// Source position (seconds) at an arbitrary produced output index, used by
    /// the worker to anchor a new tempo segment.
    fn position_at(&self, out: u64) -> f64 {
        let frames_per_sec = self.frames_per_sec();
        let segments = self
            .segments
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let index = segments
            .partition_point(|segment| segment.out <= out)
            .saturating_sub(1);
        let segment = segments.get(index);
        match segment {
            Some(segment) => {
                segment.pos_secs
                    + out.saturating_sub(segment.out) as f64 / frames_per_sec * segment.tempo as f64
            }
            None => 0.0,
        }
    }

    /// Reset the playhead mapping to a fresh constant-tempo segment.
    fn reset_position(&self, base_secs: f64, tempo: f32) {
        let mut segments = self
            .segments
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *self.progress.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(Progress::default());
        segments.clear();
        segments.push_back(Segment {
            out: 0,
            pos_secs: base_secs,
            tempo,
        });
        self.waveform_sequence.store(0, Ordering::Release);
        for sample in &self.waveform {
            sample.store(0, Ordering::Relaxed);
        }
        self.spectrum_sequence.store(0, Ordering::Release);
        for sample in &self.spectrum {
            sample.store(0, Ordering::Relaxed);
        }
    }

    fn waveform_samples(&self) -> (u64, Vec<f32>) {
        let sequence = self.waveform_sequence.load(Ordering::Acquire);
        let count = sequence.min(WAVEFORM_SLOTS as u64) as usize;
        let start = sequence.saturating_sub(count as u64);
        let samples = (0..count)
            .map(|offset| {
                f32::from_bits(
                    self.waveform[(start as usize + offset) % WAVEFORM_SLOTS]
                        .load(Ordering::Relaxed),
                )
            })
            .collect();
        (sequence, samples)
    }

    /// Publish one completed waveform bucket from the output callback.
    fn push_waveform_sample(&self, peak: f32) {
        let sequence = self.waveform_sequence.load(Ordering::Relaxed);
        self.waveform[(sequence as usize) % WAVEFORM_SLOTS]
            .store(peak.to_bits(), Ordering::Relaxed);
        self.waveform_sequence
            .store(sequence + 1, Ordering::Release);
    }

    fn push_spectrum_sample(&self, sample: f32) {
        let sequence = self.spectrum_sequence.load(Ordering::Relaxed);
        self.spectrum[(sequence as usize) % SPECTRUM_SIZE]
            .store(sample.to_bits(), Ordering::Relaxed);
        self.spectrum_sequence
            .store(sequence + 1, Ordering::Release);
    }

    fn spectrum_samples(&self) -> Vec<f32> {
        let sequence = self.spectrum_sequence.load(Ordering::Acquire);
        let count = sequence.min(SPECTRUM_SIZE as u64) as usize;
        let start = sequence.saturating_sub(count as u64);
        (0..count)
            .map(|offset| {
                f32::from_bits(
                    self.spectrum[(start as usize + offset) % SPECTRUM_SIZE]
                        .load(Ordering::Relaxed),
                )
            })
            .collect()
    }

    /// Anchor a new constant-tempo segment at the given produced output index.
    fn push_segment(&self, out: u64, pos_secs: f64, tempo: f32) {
        let mut segments = self
            .segments
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if segments.back().is_some_and(|segment| segment.out == out) {
            segments.pop_back();
        }
        segments.push_back(Segment {
            out,
            pos_secs,
            tempo,
        });
    }

    /// Interleaved samples per second (channels × sample rate).
    fn frames_per_sec(&self) -> f64 {
        let channels = self.channels.load(Ordering::Relaxed).max(1) as f64;
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1) as f64;
        rate * channels
    }

    /// Full snapshot for the initial `audio_state` pull.
    pub fn snapshot(&self) -> AudioState {
        let playing = !self.is_paused();
        let ended = self.has_ended();
        AudioState {
            playing: playing && !ended,
            position_ms: self.position_ms(),
            duration_ms: self.duration_ms.load(Ordering::Relaxed) as f64,
            ended,
            sample_rate: self.native_rate.load(Ordering::Relaxed),
            work_rate: self.sample_rate.load(Ordering::Relaxed),
            output_rate: self.device_rate.load(Ordering::Relaxed),
        }
    }
}

/// Fixed-capacity SPSC ring shared between the decode worker and the mixer.
///
/// Only the worker owns this producer; only RingSource owns its consumer.
/// rtrb owns the shared allocation and handles publication, wraparound and
/// destruction after both endpoints are dropped. No application unsafe code is
/// needed. Load/seek create a new pair; changing tempo preserves the pair.
struct Ring {
    producer: Producer<f32>,
    capacity: usize,
    done: Arc<AtomicBool>,
}

impl Ring {
    fn new(capacity: usize) -> (Self, Consumer<f32>) {
        let capacity = capacity.max(1);
        let (producer, consumer) = RingBuffer::new(capacity);
        (
            Self {
                producer,
                capacity,
                done: Arc::new(AtomicBool::new(true)),
            },
            consumer,
        )
    }

    fn is_done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    fn is_full(&self) -> bool {
        self.len() >= self.capacity
    }

    fn len(&self) -> usize {
        self.capacity.saturating_sub(self.producer.slots())
    }

    /// Room left for new samples.
    fn space(&self) -> usize {
        self.producer.slots()
    }

    /// Push as many samples as fit; returns how many were accepted.
    fn push_slice(&mut self, values: &[f32]) -> usize {
        let mut count = 0;
        for &value in values {
            if self.producer.push(value).is_err() {
                break;
            }
            count += 1;
        }
        count
    }
}

/// Non-blocking `Source` for the mixer. Declares the file's native rate and
/// channel count; `rodio` resamples/remaps it to the device configuration.
///
/// The ring holds already time-stretched output produced on the worker, so the
/// output callback only pops samples (and applies volume/mute). Playback-rate
/// changes are applied upstream, keeping the realtime path allocation- and
/// DSP-free.
struct RingSource {
    consumer: Consumer<f32>,
    done: Arc<AtomicBool>,
    shared: Arc<Shared>,
    progress: Arc<Progress>,
    generation: u64,
    channels: u16,
    rate: u32,
    /// Deck identity: 0 is the regular deck, 1 the crossfade incoming deck.
    deck: u8,
    state_left: usize,
    paused: bool,
    gain: f32,
    target_gain: f32,
    gain_step: f32,
    ramp_frames: u32,
    /// Three-band EQ for this deck, used only during a crossfade.
    bands: FadeEq,
    /// Twelve-band graphic EQ driven by the sound-settings window. It applies
    /// to every sample of both decks, fading or not.
    user_eq: GraphicEq,
    /// Chorus, flanger, delay, echo and reverb, applied after the EQ.
    effects: Effects,
    /// Look-ahead peak limiter, the last stage before the mixer sums decks.
    limiter: Limiter,
    /// `Shared::limiter_epoch` this deck last observed; a mismatch clears the
    /// look-ahead buffer after a seek or a track change.
    limiter_epoch: u64,
    /// Low/mid/high band gains in dB for the current state block.
    eq_db: (f32, f32, f32),
    /// High-pass cutoff for the filter-cut technique (`20 Hz` bypasses it).
    hp_hz: f32,
    /// Sum of squared post-gain samples in the current state block.
    bus_power: f32,
    /// Samples counted in the current state block, for the mean square.
    bus_samples: usize,
    /// Shared headroom gain applied during a crossfade (unity otherwise).
    bus_gain: f32,
    channel_cursor: u16,
    waveform_peak: f32,
    waveform_frames: usize,
    spectrum_sum: f32,
}

impl RingSource {
    /// Publish this deck's post-gain mean square for the block that just ended.
    fn publish_bus_power(&mut self, fading: bool) {
        let power = if fading && self.bus_samples > 0 {
            self.bus_power / self.bus_samples as f32
        } else {
            0.0
        };
        self.shared.deck_power[self.deck as usize].store(power.to_bits(), Ordering::Relaxed);
        self.bus_power = 0.0;
        self.bus_samples = 0;
    }

    /// Common gain reduction for the summed crossfade bus.
    ///
    /// `rodio` sums the decks after us, so the only place headroom can act is
    /// before that sum. Each deck publishes the mean square of its post-envelope
    /// output and both then scale by the same estimate of the summed power.
    /// Outside a fade a single track is always at unity, so normal playback is
    /// untouched; during a fade the equal-power envelope already keeps the
    /// power constant, so this only engages on genuinely hot material.
    fn update_bus_gain(&mut self, fading: bool) {
        if !fading {
            self.bus_gain = 1.0;
            return;
        }
        let a = f32::from_bits(self.shared.deck_power[0].load(Ordering::Relaxed));
        let b = f32::from_bits(self.shared.deck_power[1].load(Ordering::Relaxed));
        let target = bus_headroom(a, b);
        let step = if target < self.bus_gain {
            BUS_ATTACK
        } else {
            BUS_RELEASE
        };
        self.bus_gain = (self.bus_gain + (target - self.bus_gain) * step).clamp(BUS_MIN_GAIN, 1.0);
    }
}

impl Iterator for RingSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.shared.generation.load(Ordering::Relaxed) != self.generation {
            return None;
        }
        // A deck that is neither the active one nor part of an active crossfade
        // has finished its job and must leave the mixer.
        let fading = self.shared.crossfade_active();
        let is_active = self.deck == self.shared.active_deck.load(Ordering::Relaxed);
        if !is_active && !fading {
            return None;
        }
        // During a fade the outgoing deck (not necessarily `active_deck`) owns
        // the envelope clock, so promotion can flip `active_deck` first without
        // the two decks briefly swapping gains.
        let is_clock = if fading {
            self.deck == self.shared.fade_from_deck.load(Ordering::Relaxed)
        } else {
            is_active
        };
        if self.state_left == 0 {
            let (limiter_in, limiter_out) = self.limiter.take_meter();
            let limiter_gain_db = if limiter_in <= 0.0 && limiter_out <= 0.0 {
                0.0
            } else {
                self.limiter.gain_reduction_db()
            };
            self.shared
                .publish_limiter_meter(limiter_in, limiter_out, limiter_gain_db);
            self.publish_bus_power(fading);
            self.update_bus_gain(fading);
            self.paused = self.shared.is_paused();
            let target = if self.shared.muted.load(Ordering::Relaxed) {
                0.0
            } else {
                self.shared.volume()
                    * self.shared.transition_gain()
                    * self.shared.deck_gain(self.deck)
            };
            if target != self.target_gain {
                self.target_gain = target;
                self.ramp_frames = (self.rate / 100).max(1);
                self.gain_step = (target - self.gain) / self.ramp_frames as f32;
            }
            self.eq_db = if fading {
                self.shared.deck_eq_db(self.deck)
            } else {
                (0.0, 0.0, 0.0)
            };
            self.hp_hz = if fading {
                self.shared.deck_highpass_hz(self.deck)
            } else {
                20.0
            };
            let (eq_enabled, eq_gains, eq_preamp) = self.shared.equalizer_params();
            self.user_eq.configure(eq_enabled, &eq_gains, eq_preamp);
            let fx = self.shared.effects();
            self.effects.configure(&fx);
            // A seek / track change bumps the epoch so no look-ahead tail or
            // gain envelope from the previous position can leak into this one.
            let epoch = self.shared.limiter_epoch();
            if epoch != self.limiter_epoch {
                self.limiter.reset();
                self.limiter_epoch = epoch;
            }
            self.limiter.configure(self.shared.limiter_params());
            self.state_left =
                SOURCE_STATE_BLOCK.div_ceil(self.channels as usize) * self.channels as usize;
        }
        self.state_left -= 1;
        // Paused: emit silence without consuming, so the playhead and the
        // crossfade clock both freeze.
        if self.paused {
            return Some(0.0);
        }
        // After observing EOF, recheck the queue: an earlier empty observation
        // may have preceded the producer's final push. Release/acquire on done
        // publishes all final samples before termination is considered.
        let mut popped = self.consumer.pop().ok();
        let done = popped.is_none() && self.done.load(Ordering::Acquire);
        if done {
            popped = self.consumer.pop().ok();
        }
        match popped {
            Some(value) => {
                // The outgoing deck is the single clock master for the envelope;
                // both decks are consumed at the same frame rate during a fade.
                // If the incoming deck is starved, freeze the clock so the
                // outgoing track is not faded into silence.
                if is_clock
                    && self.channel_cursor == 0
                    && !self.shared.fade_starved.load(Ordering::Relaxed)
                {
                    self.shared.fade_clock.fetch_add(1, Ordering::Relaxed);
                }
                if fading && !is_clock {
                    self.shared.fade_starved.store(false, Ordering::Relaxed);
                }
                self.progress.frames.fetch_add(1, Ordering::Relaxed);
                self.waveform_peak = self.waveform_peak.max(value.abs());
                self.spectrum_sum += value;
                if self.channel_cursor + 1 >= self.channels {
                    self.shared
                        .push_spectrum_sample(self.spectrum_sum / self.channels as f32);
                    self.spectrum_sum = 0.0;
                    self.waveform_frames += 1;
                    if self.waveform_frames >= WAVEFORM_BUCKET_FRAMES {
                        self.shared
                            .push_waveform_sample(self.waveform_peak.clamp(0.0, 1.0));
                        self.waveform_peak = 0.0;
                        self.waveform_frames = 0;
                    }
                }
                if self.channel_cursor == 0 && self.ramp_frames > 0 {
                    self.gain += self.gain_step;
                    self.ramp_frames -= 1;
                    if self.ramp_frames == 0 {
                        self.gain = self.target_gain;
                    }
                }
                let frame_channel = self.channel_cursor as usize;
                self.channel_cursor = (self.channel_cursor + 1) % self.channels;
                if is_clock
                    && fading
                    && self.channel_cursor == 0
                    && self.shared.deck_gain(self.deck) <= 0.0001
                {
                    self.shared.fade_done.store(true, Ordering::Release);
                }
                let sample = if fading {
                    let (low, mid, high) = self.eq_db;
                    self.bands.set_gains_db(low, mid, high);
                    self.bands.set_highpass_hz(self.hp_hz);
                    self.bands.process(value, self.channel_cursor as usize)
                } else {
                    value
                };
                let sample = self.user_eq.process(sample, self.channel_cursor as usize);
                let sample = self.effects.process(sample, self.channel_cursor as usize);
                let output = sample * self.gain;
                let output = self.limiter.process(frame_channel, output);
                self.bus_power += output * output;
                self.bus_samples += 1;
                Some(output * self.bus_gain)
            }
            None => {
                if done {
                    if is_clock {
                        if fading {
                            // The outgoing deck hit EOF before the envelope
                            // finished: hand over immediately instead of
                            // silencing the incoming track.
                            self.shared.fade_done.store(true, Ordering::Release);
                        } else {
                            self.progress.ended.store(true, Ordering::Relaxed);
                        }
                    } else if fading {
                        // The incoming deck ended before it took over. Remember
                        // it so the handover advances the queue instead of
                        // stalling on a finished second deck.
                        self.progress.ended.store(true, Ordering::Relaxed);
                    }
                    None
                } else {
                    // Underrun: the decode worker has not caught up yet. During
                    // a fade this pauses the envelope so the outgoing deck is
                    // not faded into silence before the incoming one is ready.
                    if fading && !is_clock {
                        self.shared.fade_starved.store(true, Ordering::Relaxed);
                    }
                    self.shared.underruns.fetch_add(1, Ordering::Relaxed);
                    Some(0.0)
                }
            }
        }
    }
}

impl Source for RingSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
pub enum FadeShape {
    Beat,
    Filter,
    Natural,
}

/// Transport commands sent to the worker. Load/Play/Pause/Seek/Stop all go
/// through this channel so their order is preserved (a play issued right after
/// a load must not be dropped by the load's own state reset).
pub enum Command {
    Load {
        source_id: String,
        path: String,
        autoplay: bool,
    },
    SetTempo {
        rate: f32,
    },
    /// User-selected output quality: the output stream is reopened at this
    /// exact rate and resyncs the current track without dropping playback.
    SetQuality {
        rate: u32,
    },
    /// Select a specific output device (`None` follows the system default).
    /// On Android this only pins a `AudioManager` device identity for change
    /// detection; the actual stream still follows the system default (cpal
    /// cannot address an Android device by name).
    SetDevice {
        device_id: Option<String>,
    },
    Play,
    Pause,
    Seek {
        position_secs: f64,
    },
    Stop,
    /// Open and prefill the next track on a second deck, positioned at `in_at`.
    /// The active track keeps playing while this happens on a helper thread.
    PrepareCrossfade {
        token: u64,
        source_id: String,
        path: String,
        in_at: f64,
        /// Beat-match multiplier for the incoming deck.
        tempo_ratio: f32,
        /// Seconds after handover over which that multiplier is ramped back to
        /// 1.0 (`0` leaves the deck at its natural tempo).
        tempo_ramp_secs: f32,
    },
    /// Start the prepared crossfade envelope. Ignored (and reported as failed)
    /// when the prepared deck is not ready.
    StartCrossfade {
        token: u64,
        blend_secs: f64,
        /// Loudness compensation for the incoming deck (linear gain).
        in_gain: f32,
        /// Absolute Mix Out point the plan asked for. The engine compares it
        /// with the current playhead and trims the prepared deck by the
        /// difference so the two beat grids stay phase-aligned.
        out_at: f64,
        /// Normalised point where the outgoing deck is handed over.
        handoff: f32,
        /// Select the gain curve and any DJ filters.
        shape: FadeShape,
    },
    /// Abort a prepared/active crossfade and keep the active deck.
    CancelCrossfade,
    /// Force the output stream to reopen and re-mount the current track. Used
    /// after an interruption (e.g. a phone call) when the old stream may be
    /// dead even though the device list never changed.
    Rebuild,
}

/// Handle held in Tauri managed state. `Clone` is cheap: the sender is
/// multi-producer and the rest is shared via `Arc`.
#[derive(Clone)]
pub struct Engine {
    tx: Sender<Command>,
    shared: Arc<Shared>,
    shutdown: Arc<AtomicBool>,
}

impl Engine {
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
    }
    /// Shared snapshot, for the event thread and the `audio_state` command.
    pub fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    /// Queue a transport command for the worker.
    pub fn send(&self, command: Command) -> Result<(), AppError> {
        log::debug!("playback: transport command queued");
        self.tx
            .send(command)
            .map_err(|_| AppError::other("播放引擎已停止"))
    }
}

/// Start the engine (worker + event threads) and return its handle.
pub fn start(app: AppHandle, cache: Arc<StreamCache>, manual: Arc<ManualCache>) -> Engine {
    log::info!("playback: starting worker and event threads");
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(Shared::new());
    shared.set_app(app.clone());
    let shutdown = Arc::new(AtomicBool::new(false));

    let worker_shared = shared.clone();
    let worker_app = app.clone();
    let worker_shutdown = shutdown.clone();
    std::thread::Builder::new()
        .name("welkin-playback-worker".to_string())
        .spawn(move || {
            worker::run(
                worker_app,
                cache,
                manual,
                worker_shared,
                worker_shutdown,
                rx,
            )
        })
        .unwrap_or_else(|error| panic!("failed to start playback worker: {error}"));

    let events_shared = shared.clone();
    let events_shutdown = shutdown.clone();
    std::thread::Builder::new()
        .name("welkin-playback-events".to_string())
        .spawn(move || events::run(app, events_shared, events_shutdown))
        .unwrap_or_else(|error| panic!("failed to start playback events: {error}"));

    Engine {
        tx,
        shared,
        shutdown,
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
    }
}

mod events {
    use super::*;

    /// Push periodic state snapshots and one-shot ended/error events.
    pub fn run(app: AppHandle, shared: Arc<Shared>, shutdown: Arc<AtomicBool>) {
        let mut last_ended_generation = u64::MAX;
        // Whether the current generation has been observed playing (not ended)
        // at least once, so its end event can fire.
        let mut ended_armed = false;
        let mut last_underruns = 0u64;
        let mut state_ticks = 0u64;
        let mut last_waveform_sequence = 0u64;
        let mut planner = rustfft::FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(SPECTRUM_SIZE);
        while !shutdown.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(50));
            if shutdown.load(Ordering::Acquire) {
                break;
            }

            let state = shared.snapshot();
            // Drive the smart-transition gain envelope at the fast tick rate
            // (50 ms) so fades stay smooth without an extra timer thread.
            if let Some(context) = app.try_state::<crate::playback::context::PlaybackContext>() {
                context.on_tick(&state);
            }
            // State remains intentionally low frequency; waveform samples use
            // the faster loop below without making transport events noisy.
            state_ticks += 1;
            let emit_state = state_ticks >= (STATE_INTERVAL_MS / 50);
            if emit_state {
                state_ticks = 0;
                let _ = app.emit("audio:state", state);
                // MPRIS receives the position through the playback snapshot;
                // update it every state tick instead of once per second.
                if let Some(context) = app.try_state::<crate::playback::context::PlaybackContext>()
                {
                    context.apply_to_media_control();
                }
                log::debug!(
                    "playback: state playing={} pos={:.3}s dur={:.3}s ended={} played={}",
                    state.playing,
                    state.position_ms / 1000.0,
                    state.duration_ms / 1000.0,
                    state.ended,
                    shared.played(),
                );
            }
            // Limiter meter for the sound-settings graph. It is cheap, so it
            // rides the 50 ms tick: the graph keeps scrolling while a track
            // plays and simply flattens when the transport is idle.
            let _ = app.emit("audio:limiter", shared.take_limiter_meter());
            let (waveform_sequence, waveform) = shared.waveform_samples();
            let should_emit_waveform = waveform_sequence != last_waveform_sequence;
            if should_emit_waveform {
                last_waveform_sequence = waveform_sequence;
                let _ = app.emit("audio:waveform", waveform);
            }
            let samples = shared.spectrum_samples();
            if samples.len() == SPECTRUM_SIZE {
                let mut buffer: Vec<rustfft::num_complex::Complex<f32>> = samples
                    .into_iter()
                    .map(|sample| rustfft::num_complex::Complex::new(sample, 0.0))
                    .collect();
                let mean =
                    buffer.iter().map(|sample| sample.re).sum::<f32>() / SPECTRUM_SIZE as f32;
                for sample in &mut buffer {
                    sample.re -= mean;
                }
                fft.process(&mut buffer);
                let magnitudes = buffer[..SPECTRUM_SIZE / 2]
                    .iter()
                    .map(|sample| (sample.norm() / SPECTRUM_SIZE as f32 * 2.0).min(1.0))
                    .collect();
                let _ = app.emit(
                    "audio:spectrum",
                    SpectrumPayload {
                        sample_rate: shared.sample_rate.load(Ordering::Relaxed),
                        magnitudes,
                    },
                );
            }
            // Surface buffer underruns: silence injected before the decoder
            // caught up (debug level; hidden at the default `Info` cap).
            let underruns = shared.underruns.load(Ordering::Relaxed);
            if underruns > last_underruns {
                log::debug!(
                    "playback: {} underrun sample(s) since last tick (playing={}, ended={})",
                    underruns - last_underruns,
                    state.playing,
                    shared.has_ended(),
                );
                last_underruns = underruns;
            }

            if let Some(failure) = shared
                .failure
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
            {
                let _ = app.emit("audio:error", failure);
                if let Some(context) = app.try_state::<crate::playback::context::PlaybackContext>()
                {
                    context.preview(None);
                }
            }

            let generation = shared.generation.load(Ordering::Relaxed);
            // A load bumps the generation before it clears `ended`, so a sample
            // taken in between still carries the previous track's `ended` flag
            // under the new generation. Requiring a generation to be seen alive
            // (ended == false) before its end can fire makes the emit exactly
            // once per playback session, instead of advancing two tracks.
            if generation != last_ended_generation {
                last_ended_generation = generation;
                ended_armed = false;
            }
            if !state.ended {
                ended_armed = true;
            }
            if state.ended && ended_armed {
                ended_armed = false;
                let _ = app.emit("audio:ended", ());
                // Auto-advance the queue in Rust so playback survives a dead or
                // throttled webview. The webview no longer drives next/previous;
                // the context owns the queue and reloads the engine directly.
                if let Some(context) = app.try_state::<crate::playback::context::PlaybackContext>()
                {
                    context.on_ended();
                }
            }
        }
    }
}

mod worker {
    use super::*;

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn slow_tempo_does_not_decode_ahead_to_eof_or_build_a_huge_flush_tail() {
            let rate = 1000u32;
            let channels = 2u16;
            let samples = rate * channels as u32 * 40;
            let data_len = samples * 2;
            let mut wav = Vec::new();
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_len).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&channels.to_le_bytes());
            wav.extend_from_slice(&rate.to_le_bytes());
            wav.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
            wav.extend_from_slice(&(channels * 2).to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_len.to_le_bytes());
            wav.resize(44 + data_len as usize, 0);
            let byte_len = wav.len() as u64;
            let decoder =
                build_decoder(Box::new(std::io::Cursor::new(wav)), Some(byte_len)).unwrap();
            let shared = Shared::new();
            shared.channels.store(channels as u32, Ordering::Relaxed);
            shared.sample_rate.store(rate, Ordering::Relaxed);
            shared.set_tempo(0.25);
            shared.reset_position(0.0, 0.25);
            let mut current = Current {
                decoder,
                pending: Vec::new(),
                native: Vec::new(),
                resampler: None,
                source_done: false,
                stretch: build_stretch(rate, channels, 0.25).unwrap(),
                applied_tempo: 0.25,
                direct: false,
                draining: false,
                drain_flushed: false,
                drain_tail: Vec::new(),
                drain_pos: 0,
                out_made: 0,
                scratch: Vec::new(),
                tail: Vec::new(),
                tail_pos: 0,
                flushed: false,
                source_id: String::new(),
                path: String::new(),
                last_trace: std::time::Instant::now(),
            };
            let (mut ring, mut consumer) = Ring::new(800);
            ring.done.store(false, Ordering::Release);
            for _ in 0..30 {
                Worker::pump(
                    &shared,
                    &mut ring,
                    &mut current,
                    channels as usize,
                    0.25,
                    true,
                );
                while consumer.pop().is_ok() {}
            }
            assert!(
                !current.source_done,
                "decoded 40 seconds before playing even 12"
            );
            assert!(!current.flushed);
            assert!(current.stretch.buffered() < DECODE_CHUNK);
        }
    }

    /// Build a rodio decoder that reports the stream's real byte length. The
    /// length is what lets Symphonia's demuxers binary-search for a seek target;
    /// without it seeking degrades to forward-only (see `Cargo.toml`).
    fn build_decoder(
        reader: Box<dyn ReadSeek>,
        byte_len: Option<u64>,
    ) -> Result<Decoder<Box<dyn ReadSeek>>, AppError> {
        // A growing remote cache has a Seek implementation, but its end
        // position is not known yet. Marking it seekable makes Symphonia probe
        // with SeekFrom::End and wait for the entire download before emitting
        // the first sample. Only a source with a real byte length can safely
        // use the random-access decoder path.
        let builder = Decoder::builder()
            .with_data(reader)
            .with_seekable(byte_len.is_some());
        let builder = match byte_len {
            Some(len) => builder.with_byte_len(len),
            None => builder,
        };
        builder
            .build()
            .map_err(|error| AppError::other(error.to_string()))
    }

    /// Open a decoder for the incoming crossfade deck and position it at the
    /// musical Mix In point. Runs on a helper thread.
    fn prepare_decoder(
        app: &AppHandle,
        cache: &Arc<StreamCache>,
        manual: &Arc<ManualCache>,
        source_id: &str,
        path: &str,
        in_at: f64,
    ) -> Result<PreparedIncoming, String> {
        let target = if in_at.is_finite() {
            in_at.max(0.0).min(1.0e12)
        } else {
            0.0
        };
        let (reader, byte_len) =
            open_track_inactive(app, cache, manual, source_id, path).map_err(|e| e.to_string())?;
        let mut decoder = build_decoder(reader, byte_len).map_err(|e| e.to_string())?;
        let channels = decoder.channels().max(1);
        let native_rate = decoder.sample_rate().max(1);
        let duration_ms = decoder
            .total_duration()
            .map(|value| value.as_millis() as u64)
            .unwrap_or(0);
        if target > 0.05 {
            if decoder.try_seek(Duration::from_secs_f64(target)).is_err() {
                if target > MAX_FORWARD_SEEK_SECONDS {
                    return Err(format!("incoming stream cannot seek to {target:.3}s"));
                }
                // Rebuild and skip forward: bounded so a non-seekable remote
                // stream cannot make preparation run for minutes.
                let (reader, byte_len) = open_track_inactive(app, cache, manual, source_id, path)
                    .map_err(|e| e.to_string())?;
                let mut fresh = build_decoder(reader, byte_len).map_err(|e| e.to_string())?;
                let samples = (target * native_rate as f64 * channels as f64) as u64;
                for _ in 0..samples {
                    if fresh.next().is_none() {
                        break;
                    }
                }
                decoder = fresh;
            }
        }
        Ok(PreparedIncoming {
            decoder,
            channels,
            native_rate,
            duration_ms,
            source_id: source_id.to_string(),
            path: path.to_string(),
            in_at: target,
        })
    }

    /// Build the second deck from a decoder that was opened and positioned on
    /// the preparation thread. This runs there too, so the blocking first reads
    /// never touch the worker that is still feeding the audible deck.
    fn build_incoming(
        shared: &Arc<Shared>,
        prepared: PreparedIncoming,
        tempo_ratio: f32,
        tempo_ramp_secs: f32,
    ) -> Result<IncomingDeck, String> {
        // Match the active deck's work rate so both rings are consumed at the
        // same frame rate and the shared fade clock stays aligned.
        let work_rate = shared.sample_rate.load(Ordering::Relaxed).max(1);
        let channels = prepared.channels.max(1);
        // Beat-match the incoming deck to the outgoing one, on top of the
        // user's playback rate (including any post-handover tempo ramp still
        // running from the previous transition). The ratio is clamped to the
        // stretcher's range.
        let tempo_ratio = if tempo_ratio.is_finite() && tempo_ratio > 0.0 {
            tempo_ratio.clamp(0.25, 4.0)
        } else {
            1.0
        };
        let tempo = (shared.tempo() * shared.deck_tempo() * tempo_ratio)
            .clamp(wsola::MIN_TEMPO, wsola::MAX_TEMPO);
        let stretch = build_stretch(work_rate, channels, tempo).map_err(|e| e.to_string())?;
        let capacity = output_samples(work_rate, channels, CROSSFADE_BUFFER_MILLIS);
        let (mut ring, consumer) = Ring::new(capacity);
        ring.done.store(false, Ordering::Release);
        let mut current = Current {
            decoder: prepared.decoder,
            pending: Vec::with_capacity(DECODE_CHUNK),
            native: Vec::new(),
            resampler: (work_rate != prepared.native_rate)
                .then(|| Resampler::new(prepared.native_rate, work_rate, channels as usize)),
            source_done: false,
            stretch,
            applied_tempo: tempo,
            direct: tempo == 1.0,
            draining: false,
            drain_flushed: false,
            drain_tail: Vec::new(),
            drain_pos: 0,
            out_made: 0,
            scratch: Vec::with_capacity(STRETCH_REFILL),
            tail: Vec::new(),
            tail_pos: 0,
            flushed: false,
            source_id: prepared.source_id.clone(),
            path: prepared.path.clone(),
            last_trace: std::time::Instant::now(),
        };
        // Fill the whole ring so the fade starts without an underrun.
        while !ring.is_full() && !ring.is_done() {
            let before = ring.len();
            Worker::pump(
                shared,
                &mut ring,
                &mut current,
                channels as usize,
                tempo,
                false,
            );
            if ring.len() == before {
                break;
            }
        }
        if ring.len() == 0 {
            return Err("incoming deck produced no audio".to_string());
        }
        Ok(IncomingDeck {
            current,
            ring,
            consumer: Some(consumer),
            deck: 0,
            channels,
            work_rate,
            native_rate: prepared.native_rate,
            duration_ms: prepared.duration_ms,
            source_id: prepared.source_id,
            path: prepared.path,
            progress: Arc::new(Progress::default()),
            in_at: prepared.in_at,
            tempo_ratio,
            tempo_ramp_secs: if tempo_ramp_secs.is_finite() {
                tempo_ramp_secs.clamp(0.0, 60.0)
            } else {
                0.0
            },
        })
    }

    /// Linear-interpolating sample-rate converter, run on the worker thread.
    ///
    /// This is deliberately the same arithmetic rodio's `UniformSourceIterator`
    /// uses in the realtime callback, but moved off the audio thread and fed
    /// from the engine's own buffers. It keeps inter-channel phase (all channels
    /// advance together) and is stateful across `process` calls, so a decoded
    /// chunk stream converts incrementally. Used only to bring a file *down* to
    /// the device rate; equal rates bypass it entirely.
    struct Resampler {
        /// Input frames consumed per output frame (`from / to`).
        step: f64,
        /// Fractional read position within `buf`, in frames.
        pos: f64,
        /// Leftover input frames (interleaved), carried across calls.
        buf: Vec<f32>,
        channels: usize,
    }

    impl Resampler {
        fn new(from: u32, to: u32, channels: usize) -> Self {
            Self {
                step: from as f64 / to as f64,
                pos: 0.0,
                buf: Vec::new(),
                channels,
            }
        }

        /// Append `input` (interleaved frames) and emit converted frames to `dst`.
        fn process(&mut self, input: &[f32], dst: &mut Vec<f32>) {
            let ch = self.channels;
            self.buf.extend_from_slice(input);
            let frames = self.buf.len() / ch;
            if frames < 2 {
                return;
            }
            let last = (frames - 1) as f64;
            while self.pos < last {
                let i = self.pos.floor() as usize;
                let frac = (self.pos - i as f64) as f32;
                for c in 0..ch {
                    let a = self.buf[i * ch + c];
                    let b = self.buf[(i + 1) * ch + c];
                    dst.push(a + (b - a) * frac);
                }
                self.pos += self.step;
            }
            // Drop frames that can never be read again, keeping the frame the
            // next `pos` interpolates from. `pos` stays relative to the new
            // buffer, so the absolute read position is unchanged.
            let keep = (self.pos.floor() as usize).min(frames - 1);
            if keep > 0 {
                self.buf.drain(0..keep * ch);
                self.pos -= keep as f64;
            }
        }

        /// Drop all carried state, e.g. after a seek repositions the decoder.
        fn reset(&mut self) {
            self.buf.clear();
            self.pos = 0.0;
        }
    }

    struct Current {
        decoder: Decoder<Box<dyn ReadSeek>>,
        /// Samples at the work rate, not yet handed to the stretcher (or the
        /// ring, at 1.0x). This is what every downstream stage consumes.
        pending: Vec<f32>,
        /// Native-rate staging buffer, used only while `resampler` is set.
        native: Vec<f32>,
        /// Converts the file's rate to the work rate on the worker thread, so
        /// neither the realtime callback nor WSOLA ever sees the file's native
        /// high rate. `None` when the device already runs at the file's rate.
        resampler: Option<Resampler>,
        source_done: bool,
        /// Pitch-preserving time-stretcher applied inline before the ring.
        stretch: wsola::TimeStretch,
        /// Tempo most recently applied to `stretch`.
        applied_tempo: f32,
        /// True while at exactly 1.0x: the ring is fed straight from `pending`
        /// and WSOLA is skipped (it is a costly identity transform there).
        direct: bool,
        /// Set while handing playback from the stretcher back to the direct
        /// 1.0x feed: the stretcher is emptied first so no decoded audio is
        /// dropped. Stays set across `pump` calls if the ring fills mid-drain.
        draining: bool,
        /// Whether the drain has already emitted the stretcher's overlap tail.
        drain_flushed: bool,
        /// Drain output not yet accepted by the ring.
        drain_tail: Vec<f32>,
        drain_pos: usize,
        /// Interleaved output samples produced so far (anchors tempo segments).
        out_made: u64,
        /// Reused buffer for pulling stretched samples.
        scratch: Vec<f32>,
        /// End-of-stream overlap tail not yet pushed to the ring.
        tail: Vec<f32>,
        tail_pos: usize,
        flushed: bool,
        source_id: String,
        path: String,
        /// Throttles the per-second worker diagnostic line.
        last_trace: std::time::Instant,
    }

    /// Build a stretcher for the given stream format at the current tempo.
    fn build_stretch(rate: u32, channels: u16, tempo: f32) -> Result<wsola::TimeStretch, AppError> {
        let mut stretch = wsola::TimeStretch::new(
            NonZeroU32::new(rate.max(1)).expect("non-zero sample rate"),
            NonZeroU16::new(channels.max(1)).expect("non-zero channel count"),
        )
        .map_err(|error| AppError::other(error.to_string()))?;
        stretch.set_tempo(tempo);
        Ok(stretch)
    }

    /// Open an output stream pinned to the requested sample rate. `device_id`
    /// selects a specific cpal device on desktop; on Android cpal does not
    /// enumerate and its device names do not match `AudioManager` product names,
    /// so it is ignored and the system default is used (the OS routes to the
    /// active output device anyway). If the device is gone or refuses the rate we
    /// fall back to the default device so a bad preference never kills output.
    fn open_stream(
        rate: u32,
        device_id: Option<&str>,
        shared: &Arc<Shared>,
    ) -> Result<OutputStream, String> {
        #[cfg(target_os = "android")]
        let _ = device_id; // cpal follows the system default on Android.
        #[cfg(not(target_os = "android"))]
        let device = match device_id {
            Some(id) => rodio::cpal::default_host()
                .output_devices()
                .ok()
                .and_then(|devices| {
                    devices
                        .into_iter()
                        .find(|device| device.name().map(|name| name == id).unwrap_or(false))
                })
                .or_else(|| rodio::cpal::default_host().default_output_device())
                .ok_or_else(|| "no output device".to_string())?,
            None => rodio::cpal::default_host()
                .default_output_device()
                .ok_or_else(|| "no output device".to_string())?,
        };
        #[cfg(not(target_os = "android"))]
        let device = device;
        #[cfg(target_os = "android")]
        let device = rodio::cpal::default_host()
            .default_output_device()
            .ok_or_else(|| "no output device".to_string())?;
        let error_shared = shared.clone();
        let stream = OutputStreamBuilder::default()
            .with_device(device.clone())
            .with_sample_rate(rate)
            .with_error_callback(move |error| {
                // Never surface a stream failure as a silent stall: the worker
                // reopens the stream and re-mounts the track. This is what
                // recovers playback after a phone call disconnects AAudio.
                log::warn!("playback: output stream error: {error}");
                error_shared.stream_error.store(true, Ordering::Release);
            })
            .open_stream();
        match stream {
            Ok(stream) => Ok(stream),
            Err(error) => {
                log::warn!(
                    "playback engine: {rate} Hz output rejected ({error}), falling back to device default"
                );
                let error_shared = shared.clone();
                Ok::<_, String>(
                    OutputStreamBuilder::default()
                        .with_device(device)
                        .with_error_callback(move |error| {
                            log::warn!("playback: output stream error: {error}");
                            error_shared.stream_error.store(true, Ordering::Release);
                        })
                        .open_stream()
                        .map_err(|fallback| fallback.to_string())?,
                )
            }
        }
    }

    /// A fully opened, seeked and prefilled second deck waiting for the fade.
    struct IncomingDeck {
        current: Current,
        ring: Ring,
        /// Handed to the mixer when the fade starts.
        consumer: Option<Consumer<f32>>,
        /// Deck id assigned when the fade starts (the opposite of the active one).
        deck: u8,
        channels: u16,
        work_rate: u32,
        native_rate: u32,
        duration_ms: u64,
        source_id: String,
        path: String,
        progress: Arc<Progress>,
        /// Absolute source position where this deck starts.
        in_at: f64,
        /// Beat-match multiplier applied on top of the user's playback rate.
        tempo_ratio: f32,
        /// Seconds after handover over which `tempo_ratio` is ramped back to
        /// natural tempo (`0` keeps the deck at its measured tempo).
        tempo_ramp_secs: f32,
    }

    /// Decoder produced by the preparation thread.
    struct PreparedIncoming {
        decoder: Decoder<Box<dyn ReadSeek>>,
        channels: u16,
        native_rate: u32,
        duration_ms: u64,
        source_id: String,
        path: String,
        in_at: f64,
    }

    type PrepareResult = (u64, Result<IncomingDeck, String>);

    struct Worker {
        app: AppHandle,
        cache: Arc<StreamCache>,
        manual: Arc<ManualCache>,
        shared: Arc<Shared>,
        ring: Ring,
        shutdown: Arc<AtomicBool>,
        /// Kept alive for the worker's lifetime; sources are added to its mixer.
        stream: OutputStream,
        /// Device output rate, in samples per second. The work rate never
        /// exceeds it: a 96 kHz file plays on a 48 kHz device at 48 kHz, with
        /// WSOLA and the ring all running at 48 kHz. While a track is loaded
        /// this equals the file's native rate capped by `selected_rate`, so a
        /// lower-rate file is never upsampled to a higher output rate.
        device_rate: u32,
        /// The user's chosen output-quality ceiling (from the picker). The live
        /// `device_rate` is `min(selected_rate, file rate)`, so HD files use the
        /// higher rate and lower-rate files stay at their native rate.
        selected_rate: u32,
        /// The device the user asked for, or `None` to follow the system default.
        /// On Android this is only used to detect change and to report a pin; the
        /// actual stream opening ignores it (cpal follows the system default).
        selected_device: Option<String>,
        current: Option<Current>,
        /// Second deck used by an overlapping crossfade.
        incoming: Option<IncomingDeck>,
        /// Result channel for decoders opened on the preparation thread.
        prepare_tx: Sender<PrepareResult>,
        prepare_rx: Receiver<PrepareResult>,
        /// Token of the crossfade currently being prepared.
        prepare_token: u64,
        pending_tempo: Option<f32>,
        /// Throttles the worker-loop heartbeat.
        last_trace: std::time::Instant,
        /// Signature of the device list observed on the previous poll (a sorted,
        /// canonical string of `type:name`), so a change can be detected without
        /// any platform-native event hooks. On Android this is the
        /// `AudioManager` list; on desktop it is the cpal default device name.
        bound_device_signature: String,
        /// Throttles the device-change poll to roughly once per second.
        last_device_check: std::time::Instant,
        /// Playhead (in output frames) at the last time the watchdog observed
        /// progress, used to detect a dead output callback.
        watched_played: u64,
        /// When `watched_played` last changed, or the watchdog last reset while
        /// paused/ended.
        last_progress_at: std::time::Instant,
        /// Throttles stream rebuilds requested by a stall or a stream error.
        last_stream_rebuild: std::time::Instant,
        /// Post-handover ramp that returns a beat-matched deck to natural
        /// tempo. `None` outside the ramp.
        tempo_ramp: Option<TempoRamp>,
    }

    pub fn run(
        app: AppHandle,
        cache: Arc<StreamCache>,
        manual: Arc<ManualCache>,
        shared: Arc<Shared>,
        shutdown: Arc<AtomicBool>,
        rx: Receiver<Command>,
    ) {
        log::info!("playback: worker thread starting, opening output stream");
        shared.worker_started.store(true, Ordering::Release);
        // Open at a sane default rate rather than cpal's 44.1 kHz hard-coded
        // default, which on ALSA/PipeWire/Pulse prefers 44.1 kHz even on 48 kHz
        // hardware. The frontend pins the real rate via `audio_set_quality`
        // before the first track loads, which reopens the stream.
        let initial_rate = default_output_rate();
        let stream = open_stream(initial_rate, None, &shared).or_else(|error| {
            log::warn!("playback engine: opening {initial_rate} Hz output failed ({error}); using device default");
            let error_shared = shared.clone();
            OutputStreamBuilder::default()
                .with_error_callback(move |stream_error| {
                    log::warn!("playback: output stream error: {stream_error}");
                    error_shared.stream_error.store(true, Ordering::Release);
                })
                .open_stream()
                .map_err(|fallback| fallback.to_string())
        });
        let Ok(stream) = stream else {
            log::error!("playback engine: no audio output device available");
            *shared
                .failure
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(ErrorInfo {
                code: "AUDIO_DEVICE".to_string(),
                message: "无法打开音频输出设备".to_string(),
            });
            return;
        };
        log::info!("playback: output stream opened, worker started");
        let config = stream.config();
        let device_rate = config.sample_rate();
        log::info!("playback: device output {device_rate} Hz (work rate caps at this)");

        let (prepare_tx, prepare_rx) = mpsc::channel();
        let mut worker = Worker {
            app,
            cache,
            manual,
            shared,
            shutdown,
            ring: Ring::new(1).0,
            stream,
            device_rate,
            selected_rate: initial_rate,
            selected_device: None,
            current: None,
            incoming: None,
            prepare_tx,
            prepare_rx,
            prepare_token: 0,
            pending_tempo: None,
            last_trace: std::time::Instant::now(),
            bound_device_signature: device_signature(),
            last_device_check: std::time::Instant::now(),
            watched_played: 0,
            last_progress_at: std::time::Instant::now(),
            last_stream_rebuild: std::time::Instant::now(),
            tempo_ramp: None,
        };
        worker.publish_device_rates();
        worker.loop_forever(rx);
    }

    impl Worker {
        /// Publish the live stream rate, the device's advertised maximum, and
        /// Publish the live stream rate so the quality UI reflects reality.
        fn publish_device_rates(&self) {
            self.shared
                .device_rate
                .store(self.device_rate, Ordering::Relaxed);
        }

        /// Apply a new output-quality preference: reopen the output stream at
        /// `min(rate, current file rate)` and resync the current track. The
        /// output rate is never raised above the file's native rate, so a 48 kHz
        /// track on a 96 kHz selection plays natively at 48 kHz instead of
        /// being upsampled.
        fn set_quality(&mut self, rate: u32) {
            self.cancel_crossfade();
            self.selected_rate = rate;
            let file_rate = self.shared.native_rate.load(Ordering::Relaxed);
            let target = if file_rate > 0 {
                rate.min(file_rate)
            } else {
                rate
            };
            if target == self.device_rate {
                return;
            }
            log::info!("playback: quality change requested -> {rate} Hz (file {file_rate} Hz, opening {target} Hz)");
            let was_paused = self.shared.is_paused();
            let location = self
                .shared
                .location
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            let position = self.shared.position_secs();

            let stream = match open_stream(target, self.selected_device.as_deref(), &self.shared) {
                Ok(stream) => stream,
                Err(error) => {
                    log::error!("playback engine: reopening output stream failed: {error}");
                    *self
                        .shared
                        .failure
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(ErrorInfo {
                        code: "AUDIO_DEVICE".to_string(),
                        message: "无法切换音频输出设备参数".to_string(),
                    });
                    return;
                }
            };
            let actual = stream.config().sample_rate();
            // Report the rate we actually got, which may differ from the ask if
            // the device rejected it and we fell back to its default.
            self.stream = stream;
            self.device_rate = actual;
            self.shared.stream_error.store(false, Ordering::Release);
            self.publish_device_rates();
            log::info!("playback: output stream reopened at {actual} Hz (asked {target})");

            // The old mixer's sources are invalidated by the generation bump;
            // rebuild the current track against the new stream.
            self.bump_generation();
            self.ring = Ring::new(1).0;
            self.ring.done.store(true, Ordering::Release);
            self.current = None;
            let Some((source_id, path)) = location else {
                return;
            };
            self.load(&source_id, &path, !was_paused);
            if position > 0.0 {
                self.seek(position);
                self.shared.set_paused(was_paused);
            }
        }

        /// Reopen the output stream for the current device/rate selection and
        /// re-mount the playing track at its current position. Used both when the
        /// user changes quality/device and when the output device changes under
        /// us (headphone plug, etc.). Forced: unlike `set_quality` it never short
        /// circuits on `target == device_rate`, because the stream handle itself
        /// may have been invalidated by the OS-level device change.
        ///
        /// Returns `true` when the stream was actually (re)opened.
        fn rebuild_stream(&mut self) -> bool {
            self.cancel_crossfade();
            let file_rate = self.shared.native_rate.load(Ordering::Relaxed);
            let target = if file_rate > 0 {
                self.selected_rate.min(file_rate)
            } else {
                self.selected_rate
            };
            log::info!(
                "playback: rebuilding output stream for device {:?} at {target} Hz (current {})",
                self.selected_device,
                self.device_rate,
            );
            let was_paused = self.shared.is_paused();
            let location = self
                .shared
                .location
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            let position = self.shared.position_secs();

            let stream = match open_stream(target, self.selected_device.as_deref(), &self.shared) {
                Ok(stream) => stream,
                Err(error) => {
                    log::error!("playback engine: rebuilding output stream failed: {error}");
                    *self
                        .shared
                        .failure
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(ErrorInfo {
                        code: "AUDIO_DEVICE".to_string(),
                        message: "无法重建音频输出设备".to_string(),
                    });
                    return false;
                }
            };
            let actual = stream.config().sample_rate();
            self.stream = stream;
            self.device_rate = actual;
            self.shared.stream_error.store(false, Ordering::Release);
            self.publish_device_rates();
            log::info!("playback: output stream rebuilt at {actual} Hz (asked {target})");

            // The old mixer's sources are invalidated by the generation bump;
            // rebuild the current track against the new stream.
            self.bump_generation();
            self.ring = Ring::new(1).0;
            self.ring.done.store(true, Ordering::Release);
            self.current = None;
            let Some((source_id, path)) = location else {
                // No track loaded: just publish the fresh device list/rate so the
                // device picker reflects the new capability.
                self.emit_device_changed();
                return true;
            };
            self.load(&source_id, &path, !was_paused);
            if position > 0.0 {
                self.seek(position);
            }
            self.emit_device_changed();
            true
        }

        /// Push the current device list/rate to the frontend via `audio:deviceChanged`.
        fn emit_device_changed(&self) {
            let mut info = device_info();
            info.current_rate = self.device_rate;
            info.current_device = self.selected_device.clone();
            let _ = self.app.emit("audio:deviceChanged", info);
        }

        /// Choose a specific output device (`None` = follow system default). On
        /// desktop the stream is reopened against that cpal device; on Android we
        /// call `AudioManager.routeToDevices` directly (cpal cannot address an
        /// Android device by name, so reopening the stream would not change the
        /// route). `open_stream` always falls back to the default device if the
        /// requested one is gone, so a bad selection can never kill output.
        fn set_device(&mut self, device_id: Option<String>) {
            let previous = self.selected_device.clone();
            self.selected_device = device_id;
            if self.selected_device == previous {
                return;
            }
            #[cfg(target_os = "android")]
            {
                if let Some(id) = &self.selected_device {
                    // Resolve the type from the enumerated list, then route to
                    // the matching device. The route is what actually makes
                    // audio play on the chosen device.
                    if let Some(device) = enumerate_devices().iter().find(|device| &device.id == id)
                    {
                        if let Err(error) = crate::platform::android::route_audio(
                            device.device_type as i32,
                            &device.name,
                        ) {
                            log::warn!("playback: route to {id} failed: {error}");
                            *self
                                .shared
                                .failure
                                .lock()
                                .unwrap_or_else(|error| error.into_inner()) = Some(ErrorInfo {
                                code: "AUDIO_DEVICE".to_string(),
                                message: format!("无法切换到输出设备: {error}"),
                            });
                            self.selected_device = previous;
                            return;
                        }
                    }
                } else if let Err(error) = crate::platform::android::route_audio(2, "speaker") {
                    // "Follow default" on Android means: let the OS decide. We
                    // route back to the built-in speaker so a previously pinned
                    // Bluetooth/wired device is actually released.
                    log::warn!("playback: route to default (speaker) failed: {error}");
                }
            }
            self.rebuild_stream();
        }

        /// Poll for an output-device change roughly once per second and rebuild
        /// the stream when it happens. There is no platform-native device-change
        /// event: on Android we compare the `AudioManager` device-list signature,
        /// on desktop we compare the cpal default device name. This is what
        /// recovers playback after the OS invalidates the stream (e.g. headphones
        /// unplugged on Android).
        fn check_device(&mut self) {
            if self.last_device_check.elapsed() < Duration::from_millis(900) {
                return;
            }
            self.last_device_check = std::time::Instant::now();
            let signature = device_signature();
            if signature == self.bound_device_signature {
                return;
            }
            log::info!(
                "playback: output device list changed: {:?} -> {:?}",
                self.bound_device_signature,
                signature,
            );
            // A device that disappeared was unplugged (headphones, USB DAC,
            // Bluetooth sink). Pause instead of letting the OS reroute the
            // music to the built-in speaker; the user did not ask to continue
            // on a different output. Newly added devices do not pause, so
            // plugging headphones in keeps playing through them.
            //
            // Android has a precise, immediate signal instead
            // (ACTION_AUDIO_BECOMING_NOISY in MediaPlaybackService), so this
            // fallback only runs on desktop, where the default-device name is
            // the only route information cpal exposes.
            #[cfg(not(target_os = "android"))]
            {
                let previous = self.bound_device_signature.clone();
                let current_ids = output_device_ids();
                if !previous.is_empty()
                    && !current_ids.iter().any(|id| id == &previous)
                    && !self.shared.is_paused()
                {
                    log::info!(
                        "playback: output device {previous:?} disconnected, pausing playback",
                    );
                    self.shared.set_paused(true);
                }
            }
            // A user-pinned device that is no longer in the list was
            // unplugged: drop the pin and follow the system default.
            if let Some(pinned) = &self.selected_device {
                if !enumerate_devices()
                    .iter()
                    .any(|device| &device.id == pinned)
                {
                    log::info!("playback: pinned device {pinned:?} disappeared, following default");
                    self.selected_device = None;
                    // The user explicitly chose that output; losing it should
                    // pause rather than silently continue on the speaker.
                    if !self.shared.is_paused() {
                        log::info!("playback: pinned output device disappeared, pausing playback");
                        self.shared.set_paused(true);
                    }
                }
            }
            // Do not consume the observed signature before the rebuild
            // succeeds. A failed reopen during a phone call used to clear the
            // change, so the post-call device state never triggered a retry.
            if self.last_stream_rebuild.elapsed()
                < Duration::from_millis(STREAM_REBUILD_BACKOFF_MILLIS)
            {
                return;
            }
            self.last_stream_rebuild = std::time::Instant::now();
            if self.rebuild_stream() {
                self.bound_device_signature = signature;
            }
        }

        /// Rebuild the stream as soon as the platform reports an output-stream
        /// failure, instead of waiting for the stall watchdog to time out.
        fn check_stream_error(&mut self) {
            if !self.shared.stream_error.swap(false, Ordering::AcqRel) {
                return;
            }
            if self.last_stream_rebuild.elapsed()
                < Duration::from_millis(STREAM_REBUILD_BACKOFF_MILLIS)
            {
                // Keep the request pending so a later poll retries it.
                self.shared.stream_error.store(true, Ordering::Release);
                return;
            }
            log::warn!("playback: output stream reported an error; rebuilding it");
            self.last_stream_rebuild = std::time::Instant::now();
            self.rebuild_stream();
        }

        /// Detect an output callback that has stopped draining the ring even
        /// though playback is requested and the buffer is full. The device list
        /// does not change when a phone call suspends or disconnects AAudio, so
        /// this is the independent liveness check the device poll cannot give.
        fn check_stall(&mut self) {
            let played = self.shared.played();
            if self.shared.is_paused() || self.shared.has_ended() || self.current.is_none() {
                self.watched_played = played;
                self.last_progress_at = std::time::Instant::now();
                return;
            }
            if played != self.watched_played {
                self.watched_played = played;
                self.last_progress_at = std::time::Instant::now();
                return;
            }
            if !self.ring.is_full() {
                // A ring the callback is draining, or a network-starved
                // decoder, is not a dead output stream.
                self.last_progress_at = std::time::Instant::now();
                return;
            }
            if self.last_progress_at.elapsed() < Duration::from_millis(STALL_REBUILD_MILLIS)
                || self.last_stream_rebuild.elapsed()
                    < Duration::from_millis(STREAM_REBUILD_BACKOFF_MILLIS)
            {
                return;
            }
            log::warn!(
                "playback: output callback stalled with a full ring; rebuilding the output stream",
            );
            self.last_stream_rebuild = std::time::Instant::now();
            self.rebuild_stream();
            self.watched_played = self.shared.played();
            self.last_progress_at = std::time::Instant::now();
        }

        fn loop_forever(&mut self, rx: Receiver<Command>) {
            while !self.shutdown.load(Ordering::Acquire) {
                // Drain every queued command first so seeks/pause stay snappy.
                loop {
                    match rx.try_recv() {
                        Ok(command) => self.apply(command),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }

                if let Some(rate) = self.pending_tempo.take() {
                    self.set_tempo(rate);
                }

                // Detect output-device changes (headphone plug, etc.) without any
                // platform-native event: there is none, so we poll the device
                // list / default roughly once per second. This recovers playback
                // after the OS invalidates the stream.
                self.check_stream_error();
                self.check_device();
                self.check_stall();
                self.poll_prepared();
                self.promote_crossfade();
                self.tick_tempo_ramp();

                let paused = self.shared.is_paused();
                let mut idle = true;
                if !paused {
                    // Feed the audible deck first: the incoming deck's reads can
                    // block on the network, and the track the listener hears
                    // must never be starved by crossfade preparation.
                    let mut audible_satisfied = true;
                    if let Some(current) = self.current.as_mut() {
                        if !self.ring.is_done() {
                            Worker::pump(
                                &self.shared,
                                &mut self.ring,
                                current,
                                self.shared.channels.load(Ordering::Relaxed) as usize,
                                self.shared.tempo() * self.shared.deck_tempo(),
                                true,
                            );
                            if !self.ring.is_full() {
                                idle = false;
                                audible_satisfied = false;
                            }
                        }
                    }
                    // Top the prepared incoming deck up only when the audible
                    // deck has all the audio it can hold (or has ended).
                    if audible_satisfied {
                        let incoming_tempo = self
                            .incoming
                            .as_ref()
                            .map(|incoming| {
                                (self.shared.tempo()
                                    * self.shared.deck_tempo()
                                    * incoming.tempo_ratio)
                                    .clamp(wsola::MIN_TEMPO, wsola::MAX_TEMPO)
                            })
                            .unwrap_or(1.0);
                        if let Some(incoming) = self.incoming.as_mut() {
                            if !incoming.ring.is_full() && !incoming.ring.is_done() {
                                let before = incoming.ring.len();
                                Worker::pump(
                                    &self.shared,
                                    &mut incoming.ring,
                                    &mut incoming.current,
                                    incoming.channels as usize,
                                    incoming_tempo,
                                    false,
                                );
                                if incoming.ring.len() != before {
                                    idle = false;
                                }
                            }
                        }
                    }
                }

                if self.last_trace.elapsed() >= Duration::from_secs(1) {
                    self.last_trace = std::time::Instant::now();
                    log::debug!(
                        "playback: loop idle={} paused={} done={} ring={}",
                        idle,
                        self.shared.is_paused(),
                        self.ring.is_done(),
                        self.ring.len(),
                    );
                }

                if idle {
                    match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(command) => self.apply(command),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        }

        fn apply(&mut self, command: Command) {
            match command {
                Command::Load {
                    source_id,
                    path,
                    autoplay,
                } => {
                    log::info!("playback: cmd Load {source_id}::{path} autoplay={autoplay}");
                    self.load(&source_id, &path, autoplay)
                }
                Command::SetTempo { rate } => {
                    log::debug!("playback: cmd SetTempo {rate}");
                    // Coalesce slider events drained in the same worker turn;
                    // only the newest value needs a WSOLA/ring transition.
                    self.pending_tempo = Some(rate)
                }

                Command::SetQuality { rate } => {
                    log::debug!("playback: cmd SetQuality {rate}");
                    self.set_quality(rate)
                }

                Command::SetDevice { device_id } => {
                    log::debug!("playback: cmd SetDevice {device_id:?}");
                    self.set_device(device_id);
                }

                Command::Play => {
                    log::debug!("playback: cmd Play");
                    // A paused engine whose stream died while paused (a phone
                    // call, or the OS suspending AAudio) cannot be revived by
                    // clearing the pause flag: the callback itself is gone.
                    if self.shared.stream_error.swap(false, Ordering::AcqRel) {
                        log::warn!(
                            "playback: play requested after a stream error; rebuilding the stream"
                        );
                        self.last_stream_rebuild = std::time::Instant::now();
                        self.rebuild_stream();
                    }
                    self.shared.set_paused(false)
                }
                Command::Pause => {
                    log::debug!("playback: cmd Pause");
                    self.shared.set_paused(true)
                }
                Command::Seek { position_secs } => {
                    log::debug!("playback: cmd Seek {position_secs:.3}s");
                    self.seek(position_secs)
                }
                Command::Stop => {
                    log::debug!("playback: cmd Stop");
                    self.stop()
                }
                Command::PrepareCrossfade {
                    token,
                    source_id,
                    path,
                    in_at,
                    tempo_ratio,
                    tempo_ramp_secs,
                } => {
                    log::debug!("playback: cmd PrepareCrossfade {source_id}::{path} in_at={in_at:.3} tempo={tempo_ratio:.3} ramp={tempo_ramp_secs:.2}s");
                    self.prepare_crossfade(
                        token,
                        source_id,
                        path,
                        in_at,
                        tempo_ratio,
                        tempo_ramp_secs,
                    )
                }
                Command::StartCrossfade {
                    token,
                    blend_secs,
                    in_gain,
                    out_at,
                    handoff,
                    shape,
                } => {
                    log::debug!(
                        "playback: cmd StartCrossfade blend={blend_secs:.3} gain={in_gain:.3} out_at={out_at:.3} handoff={handoff:.2} shape={shape:?}"
                    );
                    self.start_crossfade(token, blend_secs, in_gain, out_at, handoff, shape)
                }
                Command::CancelCrossfade => {
                    log::debug!("playback: cmd CancelCrossfade");
                    self.cancel_crossfade()
                }
                Command::Rebuild => {
                    log::info!("playback: cmd Rebuild");
                    self.last_stream_rebuild = std::time::Instant::now();
                    self.rebuild_stream();
                }
            }
        }

        /// Keep queued audio intact. The bounded output ring limits latency;
        /// rebuilding it here would skip audio and introduce an underrun.
        fn set_tempo(&mut self, rate: f32) {
            self.shared.set_tempo(rate);
        }

        /// Drop any post-handover tempo correction. Used when a new track is
        /// loaded or the transport jumps, where no previous beat match applies.
        fn clear_tempo_ramp(&mut self) {
            self.tempo_ramp = None;
            self.shared.set_deck_tempo(1.0);
        }

        /// Start returning the audible deck from a beat-match multiplier to its
        /// natural tempo. The ramp is measured in played output frames, so it
        /// freezes with the transport instead of racing a wall clock.
        fn begin_tempo_ramp(&mut self, from: f32, secs: f32) {
            let frames = (secs.max(0.0) as f64 * self.shared.frames_per_sec()).round() as u64;
            if secs <= 0.05 || frames == 0 || !from.is_finite() || (from - 1.0).abs() < 1e-3 {
                self.shared.set_deck_tempo(1.0);
                self.tempo_ramp = None;
                return;
            }
            self.shared.set_deck_tempo(from);
            self.tempo_ramp = Some(TempoRamp {
                from,
                to: 1.0,
                start: self.shared.played(),
                frames,
                last: from,
            });
        }

        /// Advance the post-handover ramp on the worker loop.
        ///
        /// The value only reaches the stretcher once it moved by 0.15 %, which
        /// keeps the tempo-segment bookkeeping at a few entries per second while
        /// the audible rate still changes smoothly.
        fn tick_tempo_ramp(&mut self) {
            let Some(ramp) = self.tempo_ramp else {
                return;
            };
            let elapsed = self.shared.played().saturating_sub(ramp.start) as f64;
            let t = (elapsed / ramp.frames.max(1) as f64).clamp(0.0, 1.0) as f32;
            let value = ramp_value(ramp.from, ramp.to, t);
            if t >= 1.0 {
                self.shared.set_deck_tempo(ramp.to);
                self.tempo_ramp = None;
            } else if (value - ramp.last).abs() >= 0.0015 {
                self.shared.set_deck_tempo(value);
                self.tempo_ramp = Some(TempoRamp {
                    last: value,
                    ..ramp
                });
            }
        }

        /// Abort any prepared/active crossfade. The audible deck is left alone
        /// and its gain returns to unity through the normal ramp.
        fn cancel_crossfade(&mut self) {
            self.prepare_token = 0;
            self.incoming = None;
            let shared = &self.shared;
            shared.reset_deck_power();
            shared.fade_active.store(false, Ordering::Release);
            shared.fade_done.store(false, Ordering::Release);
            shared.fade_starved.store(false, Ordering::Release);
            shared
                .fade_gain_in
                .store(1.0f32.to_bits(), Ordering::Release);
            shared.set_transition_gain(1.0);
            shared.set_crossfade_state(CrossfadeState::None);
        }

        /// Open the incoming track on a helper thread so a slow network read
        /// never stalls the worker that is still feeding the audible deck.
        fn prepare_crossfade(
            &mut self,
            token: u64,
            source_id: String,
            path: String,
            in_at: f64,
            tempo_ratio: f32,
            tempo_ramp_secs: f32,
        ) {
            self.cancel_crossfade();
            self.prepare_token = token;
            self.shared.set_crossfade_state(CrossfadeState::Preparing);
            let app = self.app.clone();
            let cache = self.cache.clone();
            let manual = self.manual.clone();
            let shared = self.shared.clone();
            let tx = self.prepare_tx.clone();
            let spawned = std::thread::Builder::new()
                .name("welkin-crossfade-prepare".to_string())
                .spawn(move || {
                    // Open, seek *and* prefill on this thread: the decoder's
                    // first reads may block on the network, and that must never
                    // stall the worker still feeding the audible deck.
                    let result = prepare_decoder(&app, &cache, &manual, &source_id, &path, in_at)
                        .and_then(|prepared| {
                            build_incoming(&shared, prepared, tempo_ratio, tempo_ramp_secs)
                        });
                    let _ = tx.send((token, result));
                });
            if let Err(error) = spawned {
                log::warn!("playback: could not start crossfade preparation thread: {error}");
                self.shared.set_crossfade_state(CrossfadeState::Failed);
            }
        }

        /// Collect a decoder produced by the preparation thread and turn it into
        /// a prefilled second deck.
        fn poll_prepared(&mut self) {
            loop {
                let (token, result) = match self.prepare_rx.try_recv() {
                    Ok(value) => value,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                };
                if token != self.prepare_token
                    || self.shared.crossfade_state() != CrossfadeState::Preparing
                {
                    continue;
                }
                match result {
                    Ok(deck) => {
                        log::debug!(
                            "playback: crossfade incoming deck ready ({}::{})",
                            deck.source_id,
                            deck.path,
                        );
                        self.incoming = Some(deck);
                        self.shared.set_crossfade_state(CrossfadeState::Ready);
                    }
                    Err(error) => {
                        log::warn!("playback: crossfade preparation failed: {error}");
                        self.shared.set_crossfade_state(CrossfadeState::Failed);
                    }
                }
            }
        }

        /// Begin mixing the prepared deck. The envelope clock starts now; the
        /// outgoing deck fades out and the incoming one fades in.
        ///
        /// `out_at` is the Mix Out point from the plan. The prepared deck sits
        /// at `in_at`, but the scheduler tick means we usually start a little
        /// after `out_at`; the incoming deck is trimmed by that difference so
        /// both beat grids stay phase-aligned for the whole overlap.
        fn start_crossfade(
            &mut self,
            token: u64,
            blend_secs: f64,
            in_gain: f32,
            out_at: f64,
            handoff: f32,
            shape: FadeShape,
        ) {
            let state = self.shared.crossfade_state();
            // A duplicate StartCrossfade must not tear down a fade that is
            // already running.
            if state == CrossfadeState::Fading || state == CrossfadeState::Done {
                return;
            }
            if token != self.prepare_token || state != CrossfadeState::Ready {
                self.shared.set_crossfade_state(CrossfadeState::Failed);
                return;
            }
            let position = self.shared.position_ms() / 1000.0;
            let out_tempo = (self.shared.tempo() * self.shared.deck_tempo()) as f64;
            // `position` is a source-time playhead, so convert the lag to
            // output seconds before trimming the prepared ring.
            let elapsed = crossfade_lag_secs(position, out_at, out_tempo);
            let (
                deck,
                mut consumer,
                done,
                progress,
                channels,
                rate,
                applied_tempo,
                mut in_at,
                ring_len,
            ) = {
                let active = self.shared.active_deck.load(Ordering::Relaxed).min(1);
                let deck = 1 - active;
                let Some(incoming) = self.incoming.as_mut() else {
                    self.shared.set_crossfade_state(CrossfadeState::Failed);
                    return;
                };
                let min = output_samples(incoming.work_rate, incoming.channels, 30);
                if incoming.ring.len() < min {
                    self.shared.set_crossfade_state(CrossfadeState::Failed);
                    return;
                }
                let Some(consumer) = incoming.consumer.take() else {
                    self.shared.set_crossfade_state(CrossfadeState::Failed);
                    return;
                };
                incoming.deck = deck;
                (
                    deck,
                    consumer,
                    incoming.ring.done.clone(),
                    incoming.progress.clone(),
                    incoming.channels,
                    incoming.work_rate,
                    // The rate the prefilled ring was actually produced at; a
                    // tempo change while preparing must not skew `in_at`.
                    incoming.current.applied_tempo,
                    incoming.in_at,
                    incoming.ring.len(),
                )
            };
            // Drop the audio the outgoing deck already played past the planned
            // beat, so the incoming downbeat lands on the beat the listener is
            // hearing rather than a few tens of milliseconds later.
            let requested = if shape == FadeShape::Natural {
                0
            } else {
                latency_trim_samples(elapsed, rate, channels, ring_len)
            };
            let mut dropped = 0usize;
            for _ in 0..requested {
                if consumer.pop().is_ok() {
                    dropped += 1;
                } else {
                    break;
                }
            }
            let skipped = dropped as f64 / (rate.max(1) as f64 * channels.max(1) as f64);
            if dropped > 0 {
                in_at += skipped * applied_tempo as f64;
                if let Some(incoming) = self.incoming.as_mut() {
                    incoming.in_at = in_at;
                }
            }
            // Start late but finish on the planned bar line: shorten the
            // envelope by the amount we actually skipped (the ring cap may be
            // smaller than the lag). `blend_secs` is source time, so a 1.25x
            // rate maps it to fewer output seconds.
            let blend_secs_out = if out_tempo > 0.0 {
                blend_secs / out_tempo
            } else {
                blend_secs
            };
            let blend = (blend_secs_out - skipped).max(0.2);
            let generation = self.shared.generation.load(Ordering::Relaxed);
            let frames = (blend.clamp(0.2, 30.0) * rate as f64).round() as u64;
            let shared = &self.shared;
            // Arm the envelope *before* handing the source to the mixer: the
            // audio callback may pick it up immediately, and an incoming deck
            // observed outside a fade would return `None` and be dropped.
            shared.set_transition_gain(1.0);
            let loudness_gain = if in_gain.is_finite() {
                in_gain.clamp(0.25, 4.0)
            } else {
                1.0
            };
            shared
                .fade_gain_in
                .store(loudness_gain.to_bits(), Ordering::Release);
            shared.set_fade_shape(handoff, shape);
            shared
                .fade_start_frame
                .store(shared.fade_clock.load(Ordering::Relaxed), Ordering::Release);
            shared.fade_frames.store(frames.max(1), Ordering::Release);
            shared.fade_done.store(false, Ordering::Release);
            shared.fade_starved.store(false, Ordering::Release);
            shared.reset_deck_power();
            shared.fade_from_deck.store(1 - deck, Ordering::Release);
            shared.fade_active.store(true, Ordering::Release);
            shared.set_crossfade_state(CrossfadeState::Fading);
            self.append_source(generation, channels, rate, consumer, done, progress, deck);
            log::debug!(
                "playback: crossfade started deck={deck} frames={frames} trim={dropped} elapsed={elapsed:.3}s"
            );
        }

        /// Promote the incoming deck once the envelope reaches the end.
        fn promote_crossfade(&mut self) {
            if self.shared.crossfade_state() != CrossfadeState::Fading {
                return;
            }
            if !self.shared.fade_done.swap(false, Ordering::AcqRel) {
                return;
            }
            let Some(incoming) = self.incoming.take() else {
                self.shared.set_crossfade_state(CrossfadeState::Failed);
                return;
            };
            let IncomingDeck {
                current,
                ring,
                deck,
                channels,
                work_rate,
                native_rate,
                duration_ms,
                source_id,
                path,
                progress,
                in_at,
                tempo_ratio: _,
                tempo_ramp_secs,
                ..
            } = incoming;
            // The rate the ring was actually produced at. The plan's ratio is
            // relative to the outgoing deck's *effective* rate, so this is the
            // only value that keeps the playhead mapping exact.
            let applied_tempo = current.applied_tempo;
            let shared = &self.shared;
            shared.active_deck.store(deck, Ordering::Release);
            shared.fade_active.store(false, Ordering::Release);
            shared.fade_starved.store(false, Ordering::Release);
            shared.reset_deck_power();
            shared
                .fade_gain_in
                .store(1.0f32.to_bits(), Ordering::Release);
            shared.set_transition_gain(1.0);
            let incoming_ended = progress.ended.load(Ordering::Relaxed);
            *shared.progress.lock().unwrap_or_else(|e| e.into_inner()) = progress;
            {
                let mut segments = shared.segments.lock().unwrap_or_else(|e| e.into_inner());
                segments.clear();
                segments.push_back(Segment {
                    out: 0,
                    pos_secs: in_at,
                    // The deck played through the fade at the beat-matched rate;
                    // keep that mapping so the reported playhead is correct.
                    tempo: applied_tempo.clamp(wsola::MIN_TEMPO, wsola::MAX_TEMPO),
                });
            }
            shared.channels.store(channels as u32, Ordering::Relaxed);
            shared.sample_rate.store(work_rate, Ordering::Relaxed);
            shared.native_rate.store(native_rate, Ordering::Relaxed);
            shared.duration_ms.store(duration_ms, Ordering::Relaxed);
            // The incoming track is now the one playing: move the stream cache's
            // eviction protection to it before the UI reports the new playhead.
            self.cache
                .set_active(&crate::commands::media::asset_hash(&source_id, &path));
            *shared.location.lock().unwrap_or_else(|e| e.into_inner()) = Some((source_id, path));
            shared.set_ended(incoming_ended);
            shared.set_crossfade_state(CrossfadeState::Done);
            self.current = Some(current);
            self.ring = ring;
            // Return the beat-matched deck to its natural tempo. A plan that
            // asked for no stretch still has to finish a correction inherited
            // from a previous transition, so fall back to a short ramp when the
            // deck is not already at 1.0x.
            let from = applied_tempo / shared.tempo().max(1e-6);
            let seconds = if tempo_ramp_secs > 0.05 {
                tempo_ramp_secs
            } else if (from - 1.0).abs() > 1e-3 {
                8.0
            } else {
                0.0
            };
            self.begin_tempo_ramp(from, seconds);
            log::debug!("playback: crossfade handed over to deck {deck}");
        }

        fn load(&mut self, source_id: &str, path: &str, autoplay: bool) {
            // Do not let the old source continue while the new source is being
            // opened. Apply autoplay only after the initial prefill.
            // Invalidate it before doing the potentially blocking open.  If
            // opening or decoding fails, Play must not resurrect the previous
            // track through `current`.
            self.cancel_crossfade();
            self.clear_tempo_ramp();
            self.shared.bump_limiter_epoch();
            self.bump_generation();
            self.shared.set_paused(true);
            self.shared
                .transport
                .store(Transport::Loading as u8, Ordering::Relaxed);
            self.ring = Ring::new(1).0;
            self.current = None;
            *self
                .shared
                .location
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
            // Reset the reported playhead right away: opening the new source can
            // block (network), and until then the event thread would keep
            // publishing the previous track's position, snapping the progress
            // bar back after the frontend already cleared it.
            self.shared.reset_position(0.0, self.shared.tempo());
            self.shared.clear_seek_preview();
            self.shared.duration_ms.store(0, Ordering::Relaxed);
            self.shared.set_ended(false);
            let open_started = std::time::Instant::now();
            let (reader, byte_len) =
                match open_track(&self.app, &self.cache, &self.manual, source_id, path) {
                    Ok(opened) => opened,
                    Err(error) => {
                        log::warn!(
                            "playback: open_track failed in {:?}: {error}",
                            open_started.elapsed()
                        );
                        self.fail(error.code(), &error.to_string());
                        return;
                    }
                };
            log::debug!(
                "playback: open_track ok in {:?} (byte_len={byte_len:?})",
                open_started.elapsed()
            );
            let decoder = match build_decoder(reader, byte_len) {
                Ok(decoder) => decoder,
                Err(error) => {
                    self.fail(error.code(), &error.to_string());
                    return;
                }
            };

            let channels = decoder.channels().max(1);
            let rate = decoder.sample_rate().max(1);
            // The output stream runs at `min(selected_quality, file rate)` so a
            // lower-rate file is never upsampled to a higher output rate. Reopen
            // the stream when that differs from what is currently open.
            let output_rate = self.selected_rate.min(rate);
            if output_rate != self.device_rate {
                log::info!(
                    "playback: reopening output stream for {rate} Hz file at {output_rate} Hz (quality {})",
                    self.selected_rate,
                );
                match open_stream(output_rate, self.selected_device.as_deref(), &self.shared) {
                    Ok(stream) => {
                        self.stream = stream;
                        self.device_rate = self.stream.config().sample_rate();
                        self.shared.stream_error.store(false, Ordering::Release);
                        self.publish_device_rates();
                    }
                    Err(error) => {
                        log::warn!(
                            "playback: reopening output stream at {output_rate} Hz failed: {error}"
                        );
                    }
                }
            }
            // The work rate is the nearest standard rate <= the device rate,
            // capped at the file's native rate.
            let standard = [44_100u32, 48_000, 88_200, 96_000, 176_400, 192_000];
            let cap = self.device_rate.min(rate);
            let mut work_rate = standard[0];
            for &r in &standard {
                if r <= cap {
                    work_rate = r;
                } else {
                    break;
                }
            }
            let work_rate = work_rate.max(1);
            let duration_ms = decoder
                .total_duration()
                .map(|value| value.as_millis() as u64)
                .unwrap_or(0);
            let capacity = output_samples(work_rate, channels, BUFFER_MILLIS);

            let generation = self.bump_generation();
            let (ring, consumer) = Ring::new(capacity);
            self.ring = ring;
            self.ring.done.store(false, Ordering::Relaxed);
            self.shared
                .channels
                .store(channels as u32, Ordering::Relaxed);
            self.shared.sample_rate.store(work_rate, Ordering::Relaxed);
            self.shared.native_rate.store(rate, Ordering::Relaxed);
            self.shared
                .duration_ms
                .store(duration_ms, Ordering::Relaxed);
            self.shared.set_ended(false);
            let tempo = self.shared.tempo();
            self.shared.reset_position(0.0, tempo);
            *self
                .shared
                .failure
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
            *self
                .shared
                .location
                .lock()
                .unwrap_or_else(|error| error.into_inner()) =
                Some((source_id.to_string(), path.to_string()));
            self.shared
                .transport
                .store(Transport::Paused as u8, Ordering::Relaxed);

            let stretch = match build_stretch(work_rate, channels, tempo) {
                Ok(stretch) => stretch,
                Err(error) => {
                    self.fail(error.code(), &error.to_string());
                    return;
                }
            };
            self.append_source(
                generation,
                channels,
                work_rate,
                consumer,
                self.ring.done.clone(),
                self.shared.progress(),
                self.shared.active_deck.load(Ordering::Relaxed),
            );
            self.current = Some(Current {
                decoder,
                pending: Vec::with_capacity(DECODE_CHUNK),
                native: Vec::new(),
                resampler: (work_rate != rate)
                    .then(|| Resampler::new(rate, work_rate, channels as usize)),
                source_done: false,
                stretch,
                applied_tempo: tempo,
                direct: tempo == 1.0,
                draining: false,
                drain_flushed: false,
                drain_tail: Vec::new(),
                drain_pos: 0,
                out_made: 0,
                scratch: Vec::with_capacity(STRETCH_REFILL),
                tail: Vec::new(),
                tail_pos: 0,
                flushed: false,
                source_id: source_id.to_string(),
                path: path.to_string(),
                last_trace: std::time::Instant::now(),
            });
            self.prefill();
            self.shared.set_paused(!autoplay);
            log::debug!(
                "playback: load ready {source_id}::{path} channels={channels} rate={rate} work_rate={work_rate} duration_ms={duration_ms} ring_len={} ring_done={}",
                self.ring.len(),
                self.ring.is_done(),
            );
        }

        fn seek(&mut self, position_secs: f64) {
            // A seek targets the audible track; drop any overlapping deck so
            // the transport never leaves two positions live.
            self.cancel_crossfade();
            self.clear_tempo_ramp();
            self.shared.bump_limiter_epoch();
            let tempo = self.shared.tempo();
            let Some(current) = self.current.as_mut() else {
                log::warn!("playback: seek to {position_secs:.3}s ignored, no track loaded");
                return;
            };
            // `Duration::from_secs_f64` panics for NaN, infinity, and values
            // outside Duration's range. Commands come from the frontend, so
            // sanitize them at the transport boundary.
            let target = if position_secs.is_finite() {
                position_secs.max(0.0).min(1.0e12)
            } else {
                0.0
            };
            // Never seek past the end of the resource. A stored resume point
            // from a longer track (or a click on a stale slider value) would
            // otherwise land beyond EOF, where the decoder can block reading
            // bytes that will never arrive and wedge the worker thread.
            let known_duration = self.shared.duration_ms.load(Ordering::Relaxed) as f64 / 1000.0;
            let target = if known_duration > 0.0 && target >= known_duration {
                (known_duration - 0.05).max(0.0)
            } else {
                target
            };
            let was_paused = self.shared.is_paused();
            log::debug!("playback: seek start target={target:.3}s was_paused={was_paused}");
            self.shared.set_paused(true);
            // While a seek is in flight the decoder is still positioned at the
            // old playhead, and a remote seek can take seconds (bytes must be
            // fetched, and the demuxer binary-searches the file). Publishing
            // that stale position makes the UI snap the slider back and then
            // jump forward again once the seek lands. Report the requested
            // position instead, without disturbing the real progress counters
            // (so a failed seek has nothing to undo).
            self.shared.announce_seek(target);
            let seek_started = std::time::Instant::now();
            let seek_result = current.decoder.try_seek(Duration::from_secs_f64(target));
            log::debug!(
                "playback: try_seek {target:.3}s -> {:?} in {:?}",
                seek_result
                    .as_ref()
                    .map(|_| "ok")
                    .map_err(|error| error.to_string()),
                seek_started.elapsed(),
            );
            if let Err(error) = seek_result {
                // Some Symphonia format readers (notably a partially cached
                // remote MP3/M4A stream) report themselves as unseekable even
                // though the byte source implements Seek. Recreate the decoder
                // and advance it from the beginning instead of keeping the old
                // decoder alive. Keeping the old decoder here was the source of
                // both wrong progress and clicks after dragging.
                let source_id = current.source_id.clone();
                let path = current.path.clone();
                log::debug!("decoder seek unavailable, rebuilding at {target}s: {error}");
                match open_track(&self.app, &self.cache, &self.manual, &source_id, &path)
                    .and_then(|(reader, byte_len)| build_decoder(reader, byte_len))
                {
                    Ok(mut decoder) => {
                        // The freshly opened source may now report a byte length
                        // (the file/cache finished), so a real seek can succeed
                        // where the previous decoder could not.
                        if decoder.try_seek(Duration::from_secs_f64(target)).is_ok() {
                            log::debug!(
                                "playback: rebuilt decoder seeked directly to {target:.3}s"
                            );
                        } else {
                            if target > MAX_FORWARD_SEEK_SECONDS {
                                log::warn!("playback: refusing slow forward seek to {target:.3}s");
                                *self
                                    .shared
                                    .failure
                                    .lock()
                                    .unwrap_or_else(|error| error.into_inner()) = Some(ErrorInfo {
                                    code: "SEEK_UNSUPPORTED".to_string(),
                                    message: "当前音频流不支持此位置的快速定位".to_string(),
                                });
                                self.shared.clear_seek_preview();
                                self.shared.set_paused(was_paused);
                                return;
                            }
                            let channels = decoder.channels().max(1) as u64;
                            let rate = decoder.sample_rate().max(1) as u64;
                            let samples = (target * rate as f64 * channels as f64) as u64;
                            log::debug!(
                                "playback: rebuilding decoder, skipping {samples} samples ({target:.3}s @ {rate}Hz/{channels}ch)",
                            );
                            let rebuild_started = std::time::Instant::now();
                            for _ in 0..samples {
                                if decoder.next().is_none() {
                                    break;
                                }
                            }
                            log::debug!(
                                "playback: decoder rebuild catch-up took {:?}",
                                rebuild_started.elapsed(),
                            );
                        }
                        current.decoder = decoder;
                    }
                    Err(rebuild_error) => {
                        log::warn!("playback seek rebuild failed: {rebuild_error}");
                        self.shared.clear_seek_preview();
                        self.shared.set_paused(was_paused);
                        return;
                    }
                }
            }
            current.pending.clear();
            current.native.clear();
            if let Some(resampler) = current.resampler.as_mut() {
                resampler.reset();
            }
            current.source_done = false;
            current.out_made = 0;
            current.flushed = false;
            current.tail.clear();
            current.tail_pos = 0;
            // A seek invalidates everything the stretcher had buffered.
            current.stretch.reset();
            current.stretch.set_tempo(tempo);
            current.applied_tempo = tempo;
            current.direct = tempo == 1.0;
            current.draining = false;
            current.drain_flushed = false;
            current.drain_tail.clear();
            current.drain_pos = 0;
            current.last_trace = std::time::Instant::now();

            let channels = self.shared.channels.load(Ordering::Relaxed).max(1) as u64;
            let rate = self.shared.sample_rate.load(Ordering::Relaxed).max(1) as u64;
            let generation = self.bump_generation();
            let (ring, consumer) =
                Ring::new(output_samples(rate as u32, channels as u16, BUFFER_MILLIS));
            self.ring = ring;
            self.ring.done.store(false, Ordering::Relaxed);
            self.shared.reset_position(target, tempo);
            self.shared.set_ended(false);
            self.shared.clear_seek_preview();
            self.append_source(
                generation,
                channels as u16,
                rate as u32,
                consumer,
                self.ring.done.clone(),
                self.shared.progress(),
                self.shared.active_deck.load(Ordering::Relaxed),
            );
            log::debug!(
                "playback: seek appended source gen={generation} channels={channels} rate={rate}",
            );
            self.prefill();
            log::debug!(
                "playback: seek prefill done ring_len={} ring_done={}",
                self.ring.len(),
                self.ring.is_done(),
            );
            self.shared.set_paused(was_paused);
            log::debug!("playback: seek complete target={target:.3}s paused={was_paused}");
        }

        /// Fill the ring with a little time-stretched audio before the output
        /// callback may consume it, so playback does not start on an underrun.
        fn prefill(&mut self) {
            let target = output_samples(
                self.shared.sample_rate.load(Ordering::Relaxed),
                self.shared.channels.load(Ordering::Relaxed) as u16,
                PREFILL_MILLIS,
            );
            while self.ring.len() < target && !self.ring.is_done() {
                let Some(current) = self.current.as_mut() else {
                    break;
                };
                let before = self.ring.len();
                Self::pump(
                    &self.shared,
                    &mut self.ring,
                    current,
                    self.shared.channels.load(Ordering::Relaxed) as usize,
                    self.shared.tempo() * self.shared.deck_tempo(),
                    true,
                );
                if self.ring.len() == before {
                    // Input is starved or the stream already ended; the main
                    // loop will keep filling as more becomes available.
                    break;
                }
            }
            if self.ring.is_done() {
                log::debug!(
                    "playback: prefill reached end of stream (ring_len={} target={target})",
                    self.ring.len(),
                );
            }
        }

        fn stop(&mut self) {
            self.cancel_crossfade();
            self.clear_tempo_ramp();
            self.bump_generation();
            self.ring = Ring::new(1).0;
            self.ring.done.store(true, Ordering::Release);
            self.shared
                .transport
                .store(Transport::Idle as u8, Ordering::Relaxed);
            self.shared.set_paused(true);
            self.shared.duration_ms.store(0, Ordering::Relaxed);
            self.shared.native_rate.store(0, Ordering::Relaxed);
            self.shared.set_ended(false);
            self.shared.reset_position(0.0, self.shared.tempo());
            self.shared.clear_seek_preview();
            *self
                .shared
                .location
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
            self.current = None;
        }

        /// Decode, time-stretch and push to the ring. Works incrementally so the
        /// command loop stays responsive while the ring is full or input slow.
        fn pump(
            shared: &Shared,
            ring: &mut Ring,
            current: &mut Current,
            channels: usize,
            tempo: f32,
            active: bool,
        ) {
            let channels = channels.max(1);

            if current.last_trace.elapsed() >= Duration::from_secs(1) {
                current.last_trace = std::time::Instant::now();
                log::debug!(
                    "playback: worker ring={} space={} pending={} source_done={} buffered={} out_made={} tempo={} flushed={}",
                    ring.len(),
                    ring.space(),
                    current.pending.len(),
                    current.source_done,
                    current.stretch.buffered(),
                    current.out_made,
                    current.applied_tempo,
                    current.flushed,
                );
            }
            // Push any buffered end-of-stream tail first so ordering is kept.
            Self::push_tail(ring, current);
            if current.flushed && current.tail_pos >= current.tail.len() {
                ring.done.store(true, Ordering::Release);
                return;
            }

            // Do not decode or stretch ahead while the ring is full.
            if ring.space() == 0 {
                return;
            }

            let want_direct = tempo == 1.0;

            // Leaving the direct 1.0x feed: hand the decoded-but-unqueued audio
            // to WSOLA so nothing is dropped, and anchor the new tempo segment.
            if !want_direct && current.direct && !current.draining {
                if active {
                    let boundary = current.out_made + current.stretch.available() as u64;
                    let position = shared.position_at(boundary);
                    shared.push_segment(boundary, position, tempo);
                }
                // The stretcher was drained when the direct feed began; reset it
                // so the new tempo run primes from a clean state.
                current.stretch.reset();
                let aligned = current.pending.len() / channels * channels;
                if aligned > 0 {
                    current.stretch.push(&current.pending[..aligned]);
                    current.pending.drain(0..aligned);
                }
                current.stretch.set_tempo(tempo);
                current.applied_tempo = tempo;
                current.direct = false;
            }

            // Entering 1.0x: finish whatever WSOLA still holds before switching,
            // so the identity path never clips the tail of an in-flight stretch.
            if want_direct && !current.direct && !current.draining {
                let want = current.stretch.available();
                current.drain_tail.clear();
                current.drain_tail.extend(current.stretch.pull(want));
                current.drain_pos = 0;
                current.drain_flushed = false;
                current.draining = true;
            }

            if current.draining {
                if Self::push_drain(ring, current) {
                    return;
                }
                current.draining = false;
                let now = tempo;
                if now == 1.0 {
                    current.direct = true;
                    current.applied_tempo = 1.0;
                    if active {
                        let position = shared.position_at(current.out_made);
                        shared.push_segment(current.out_made, position, 1.0);
                    }
                } else {
                    // The tempo changed again while draining: resume stretching.
                    if active {
                        let boundary = current.out_made + current.stretch.available() as u64;
                        let position = shared.position_at(boundary);
                        shared.push_segment(boundary, position, now);
                    }
                    current.stretch.reset();
                    let aligned = current.pending.len() / channels * channels;
                    if aligned > 0 {
                        current.stretch.push(&current.pending[..aligned]);
                        current.pending.drain(0..aligned);
                    }
                    current.stretch.set_tempo(now);
                    current.applied_tempo = now;
                    current.direct = false;
                }
            }

            // At exactly 1.0x, WSOLA is a costly identity transform: feed the
            // ring straight from the decoder instead (this is the common case).
            if current.direct {
                Self::direct_output(ring, current, channels);
                return;
            }

            // Apply a playback-rate change: anchor a new tempo segment at the
            // source position of the current output index, then retune.
            if (tempo - current.applied_tempo).abs() > 1e-4 {
                // Output already inside WSOLA still belongs to the old tempo.
                if active {
                    let boundary = current.out_made + current.stretch.available() as u64;
                    let position = shared.position_at(boundary);
                    shared.push_segment(boundary, position, tempo);
                }
                current.stretch.set_tempo(tempo);
                current.applied_tempo = tempo;
            }

            // Drain buffered WSOLA input before reading upstream again. At slow
            // tempos one decode chunk produces several output chunks; feeding
            // another on every call grows input without bound and eventually
            // turns flush() into a long, synchronous DSP operation.
            if Self::pull_output(ring, current, channels) > 0 {
                return;
            }

            // Only decode when WSOLA actually needs more input.
            if !current.source_done && current.pending.len() < channels {
                Self::refill(current, channels);
            }

            // Hand whole frames to the stretcher (it requires frame alignment).
            let aligned = current.pending.len() / channels * channels;
            if aligned > 0 {
                current.stretch.push(&current.pending[..aligned]);
                current.pending.drain(0..aligned);
            }

            Self::pull_output(ring, current, channels);

            // Once the source is exhausted, emit the final overlap tail exactly
            // once (when only a sub-frame remainder is left in `pending`).
            if current.source_done && current.pending.len() < channels && !current.flushed {
                current.tail.clear();
                current.tail.extend(current.stretch.flush());
                current.tail_pos = 0;
                current.flushed = true;
                Self::push_tail(ring, current);
            }

            if current.flushed && current.tail_pos >= current.tail.len() {
                ring.done.store(true, Ordering::Release);
            }
        }

        /// Decode one chunk into `pending` at the work rate, resampling the
        /// decoder's native output first when the device runs at a lower rate.
        /// Sets `source_done` at end of stream.
        fn refill(current: &mut Current, channels: usize) {
            let Current {
                decoder,
                native,
                pending,
                resampler,
                source_done,
                ..
            } = current;
            native.clear();
            let decode_started = std::time::Instant::now();
            // Fill whole frames only: the resampler interpolates frame-wise, so a
            // partial trailing frame would be dropped instead of carried over.
            let target = DECODE_CHUNK / channels * channels;
            while native.len() < target {
                match decoder.next() {
                    Some(sample) => native.push(sample),
                    None => {
                        *source_done = true;
                        break;
                    }
                }
            }
            // A blocking network read on the worker shows up here: a refill is
            // normally sub-millisecond, so anything slow means the decoder is
            // waiting on bytes (the classic post-seek stall).
            let elapsed = decode_started.elapsed();
            if !*source_done && elapsed > Duration::from_millis(200) {
                log::warn!(
                    "playback: decode refill blocked for {elapsed:?} ({} samples)",
                    native.len(),
                );
            }
            match resampler.as_mut() {
                Some(resampler) => resampler.process(native, pending),
                None => pending.extend_from_slice(native),
            }
        }

        /// At 1.0x, move decoded samples straight from `pending` into the ring
        /// and never touch the stretcher. Costs a single copy per sample instead
        /// of WSOLA's per-sample similarity search, so high-rate lossless files
        /// (96 kHz) regain the full realtime margin.
        fn direct_output(ring: &mut Ring, current: &mut Current, channels: usize) {
            loop {
                if current.pending.len() < channels {
                    if current.source_done {
                        ring.done.store(true, Ordering::Release);
                        return;
                    }
                    Self::refill(current, channels);
                    if current.pending.len() < channels {
                        if current.source_done {
                            // End of stream with nothing but a sub-frame left.
                            current.pending.clear();
                            ring.done.store(true, Ordering::Release);
                        }
                        return;
                    }
                }
                let space = ring.space();
                if space < channels {
                    return;
                }
                let aligned = space.min(current.pending.len()) / channels * channels;
                if aligned == 0 {
                    return;
                }
                let pushed = ring.push_slice(&current.pending[..aligned]);
                current.pending.drain(0..pushed);
                current.out_made += pushed as u64;
                if pushed == 0 {
                    return;
                }
            }
        }

        /// Push the stretcher's remaining buffered output while switching to the
        /// direct feed. Returns true when the ring filled and the drain must
        /// resume on the next call, false once everything was handed over.
        fn push_drain(ring: &mut Ring, current: &mut Current) -> bool {
            while current.drain_pos < current.drain_tail.len() {
                let pushed = ring.push_slice(&current.drain_tail[current.drain_pos..]);
                if pushed == 0 {
                    return true;
                }
                current.drain_pos += pushed;
                current.out_made += pushed as u64;
            }
            if !current.drain_flushed {
                current.drain_flushed = true;
                let tail: Vec<f32> = current.stretch.flush().collect();
                current.drain_tail = tail;
                current.drain_pos = 0;
                while current.drain_pos < current.drain_tail.len() {
                    let pushed = ring.push_slice(&current.drain_tail[current.drain_pos..]);
                    if pushed == 0 {
                        return true;
                    }
                    current.drain_pos += pushed;
                    current.out_made += pushed as u64;
                }
            }
            false
        }

        fn pull_output(ring: &mut Ring, current: &mut Current, channels: usize) -> usize {
            let want = ring.space().min(STRETCH_REFILL) / channels * channels;
            if want > 0 {
                {
                    let Current {
                        stretch, scratch, ..
                    } = current;
                    scratch.clear();
                    scratch.extend(stretch.pull(want));
                }
                let count = current.scratch.len();
                let mut offset = 0;
                while offset < count {
                    let pushed = ring.push_slice(&current.scratch[offset..]);
                    if pushed == 0 {
                        break;
                    }
                    offset += pushed;
                }
                current.out_made += offset as u64;
                return offset;
            }
            0
        }

        /// Push as much of the flushed tail as the ring accepts, keeping the
        /// remainder for the next call.
        fn push_tail(ring: &mut Ring, current: &mut Current) {
            while current.tail_pos < current.tail.len() {
                let pushed = ring.push_slice(&current.tail[current.tail_pos..]);
                if pushed == 0 {
                    break;
                }
                current.tail_pos += pushed;
                current.out_made += pushed as u64;
            }
        }

        /// Bump the generation counter, invalidating any `RingSource` still held
        /// by the mixer, and return the new value.
        fn bump_generation(&self) -> u64 {
            self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1
        }

        /// Add a fresh `RingSource` to the mixer for the given generation.
        fn append_source(
            &self,
            generation: u64,
            channels: u16,
            rate: u32,
            consumer: Consumer<f32>,
            done: Arc<AtomicBool>,
            progress: Arc<Progress>,
            deck: u8,
        ) {
            self.stream.mixer().add(RingSource {
                done,
                consumer,
                shared: self.shared.clone(),
                progress,
                generation,
                channels,
                rate,
                deck,
                state_left: 0,
                paused: true,
                gain: 0.0,
                target_gain: -1.0,
                gain_step: 0.0,
                ramp_frames: 0,
                bands: FadeEq::new(rate),
                user_eq: GraphicEq::new(rate),
                effects: Effects::new(rate, channels),
                limiter: Limiter::new(rate, channels),
                limiter_epoch: self.shared.limiter_epoch(),
                eq_db: (0.0, 0.0, 0.0),
                hp_hz: 20.0,
                bus_power: 0.0,
                bus_samples: 0,
                bus_gain: 1.0,
                channel_cursor: 0,
                waveform_peak: 0.0,
                waveform_frames: 0,
                spectrum_sum: 0.0,
            });
        }

        /// Record a fatal transport/decode error for the event thread.
        fn fail(&mut self, code: &str, message: &str) {
            self.cancel_crossfade();
            self.bump_generation();
            *self
                .shared
                .failure
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(ErrorInfo {
                code: code.to_string(),
                message: message.to_string(),
            });
            self.ring.done.store(true, Ordering::Release);
            self.shared
                .transport
                .store(Transport::Failed as u8, Ordering::Relaxed);
            // An error is not a natural end and must not auto-advance a queue.
            self.shared.set_ended(false);
            self.shared.clear_seek_preview();
            self.shared.duration_ms.store(0, Ordering::Relaxed);
            self.shared.native_rate.store(0, Ordering::Relaxed);
            self.shared.set_paused(true);
            *self
                .shared
                .location
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
            self.current = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(shared: Arc<Shared>, ring: &Ring, consumer: Consumer<f32>) -> RingSource {
        let limiter_epoch = shared.limiter_epoch();
        RingSource {
            consumer,
            done: ring.done.clone(),
            progress: shared.progress(),
            generation: shared.generation.load(Ordering::Relaxed),
            shared,
            channels: 2,
            rate: 1000,
            deck: 0,
            state_left: 0,
            paused: false,
            gain: 0.0,
            target_gain: -1.0,
            gain_step: 0.0,
            ramp_frames: 0,
            bands: FadeEq::new(1000),
            user_eq: GraphicEq::new(1000),
            effects: Effects::new(1000, 2),
            limiter: Limiter::new(1000, 2),
            limiter_epoch,
            eq_db: (0.0, 0.0, 0.0),
            hp_hz: 20.0,
            bus_power: 0.0,
            bus_samples: 0,
            bus_gain: 1.0,
            channel_cursor: 0,
            waveform_peak: 0.0,
            waveform_frames: 0,
            spectrum_sum: 0.0,
        }
    }

    #[test]
    fn crossfade_lag_converts_source_time_to_output_time() {
        // 50 ms of source time at 1.25x playback is 40 ms of output audio.
        assert!((crossfade_lag_secs(10.05, 10.0, 1.25) - 0.04).abs() < 1e-9);
        // Starting early, or without a valid rate, never trims.
        assert_eq!(crossfade_lag_secs(9.9, 10.0, 1.25), 0.0);
        assert_eq!(crossfade_lag_secs(10.1, 10.0, 0.0), 0.0);
        assert_eq!(crossfade_lag_secs(10.1, f64::NAN, 1.0), 0.0);
    }

    #[test]
    fn latency_trim_matches_the_elapsed_output_audio() {
        // 50 ms at 48 kHz stereo is 2400 frames / 4800 interleaved samples.
        assert_eq!(latency_trim_samples(0.05, 48_000, 2, 192_000), 4_800);
        // Negative or unknown elapsed time never trims.
        assert_eq!(latency_trim_samples(-0.1, 48_000, 2, 192_000), 0);
        assert_eq!(latency_trim_samples(f64::NAN, 48_000, 2, 192_000), 0);
        // Whole frames only, and never more than half the prefilled ring.
        assert_eq!(latency_trim_samples(10.0, 48_000, 2, 1_000), 500);
        assert_eq!(latency_trim_samples(0.000_01, 48_000, 2, 192_000), 0);
    }

    #[test]
    fn ring_empty_full_wrap_and_endpoint_drop() {
        let (mut ring, mut consumer) = Ring::new(3);
        assert!(consumer.pop().is_err());
        assert_eq!(ring.push_slice(&[1.0, 2.0, 3.0, 4.0]), 3);
        assert!(ring.is_full());
        assert_eq!(consumer.pop(), Ok(1.0));
        assert_eq!(ring.push_slice(&[4.0]), 1);
        drop(ring);
        assert_eq!(consumer.pop(), Ok(2.0));
        assert_eq!(consumer.pop(), Ok(3.0));
        assert_eq!(consumer.pop(), Ok(4.0));
        assert!(consumer.pop().is_err());

        let (mut ring, consumer) = Ring::new(1);
        drop(consumer);
        assert_eq!(ring.push_slice(&[5.0]), 1);
        drop(ring);
    }

    #[test]
    fn concurrent_ring_preserves_order_across_many_wraps() {
        let (mut ring, mut consumer) = Ring::new(7);
        let writer = std::thread::spawn(move || {
            for sample in 0..100_000 {
                while ring.push_slice(&[sample as f32]) == 0 {
                    std::thread::yield_now();
                }
            }
        });
        for sample in 0..100_000 {
            loop {
                if let Ok(value) = consumer.pop() {
                    assert_eq!(value, sample as f32);
                    break;
                }
                std::thread::yield_now();
            }
        }
        writer.join().unwrap();
    }

    #[test]
    fn eof_drains_all_samples() {
        let shared = Arc::new(Shared::new());
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        let (mut ring, consumer) = Ring::new(4);
        ring.push_slice(&[1.0; 4]);
        ring.done.store(true, Ordering::Release);
        let mut source = source(shared.clone(), &ring, consumer);
        for _ in 0..4 {
            assert!(source.next().is_some());
        }
        assert_eq!(source.next(), None);
        assert!(shared.has_ended());
    }

    #[test]
    fn generation_invalidates_mid_block_without_consuming_more_audio() {
        let shared = Arc::new(Shared::new());
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        let (mut ring, consumer) = Ring::new(4);
        ring.push_slice(&[1.0; 4]);
        let mut source = source(shared.clone(), &ring, consumer);
        assert!(source.next().is_some());
        assert!(source.state_left > 0);
        shared.generation.fetch_add(1, Ordering::SeqCst);
        assert_eq!(source.next(), None);
        assert_eq!(shared.played(), 1);
        assert_eq!(ring.len(), 3);
    }

    #[test]
    fn stale_source_counters_cannot_touch_new_position_or_ended() {
        let shared = Shared::new();
        let old = shared.progress();
        shared.reset_position(12.0, 1.0);
        old.frames.fetch_add(100, Ordering::Relaxed);
        old.ended.store(true, Ordering::Relaxed);
        assert_eq!(shared.played(), 0);
        assert!(!shared.has_ended());
        assert_eq!(shared.position_secs(), 12.0);
    }

    #[test]
    fn volume_ramp_keeps_stereo_channels_equal() {
        let shared = Arc::new(Shared::new());
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        let (mut ring, consumer) = Ring::new(20);
        ring.push_slice(&[1.0; 20]);
        let mut source = source(shared.clone(), &ring, consumer);
        let mut previous = 0.0;
        for _ in 0..10 {
            let left = source.next().unwrap();
            let right = source.next().unwrap();
            assert_eq!(left, right);
            assert!(left >= previous && left - previous <= 0.101);
            previous = left;
        }
        shared.set_volume_percent(f64::NAN);
        assert_eq!(shared.volume(), 0.0);
    }

    #[test]
    fn user_equalizer_preamp_applies_outside_a_crossfade() {
        let shared = Arc::new(Shared::new());
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        // This test isolates the pre-amp; the limiter would add its look-ahead
        // latency and hide the steady-state value behind the warm-up.
        shared.set_limiter(LimiterSettings {
            enabled: false,
            ..LimiterSettings::default()
        });
        shared.set_equalizer(true, &[0.0; BAND_COUNT], -6.0);
        let (mut ring, consumer) = Ring::new(40);
        ring.push_slice(&[1.0; 40]);
        let mut source = source(shared, &ring, consumer);
        // The volume ramp takes `rate / 100` frames; by the tenth frame the
        // source is at unity and only the pre-amp should remain.
        let mut last = 0.0;
        for _ in 0..20 {
            last = source.next().unwrap();
        }
        let expected = 10f32.powf(-6.0 / 20.0);
        assert!(
            (last - expected).abs() < 0.02,
            "got {last}, expected {expected}"
        );
    }

    #[test]
    fn segment_boundaries_remain_continuous_and_same_index_is_coalesced() {
        let shared = Shared::new();
        shared.sample_rate.store(1000, Ordering::Relaxed);
        shared.channels.store(2, Ordering::Relaxed);
        shared.reset_position(10.0, 1.0);
        shared.push_segment(2000, 11.0, 2.0);
        shared.push_segment(2000, 11.0, 0.5);
        assert_eq!(shared.position_at(1000), 10.5);
        assert_eq!(shared.position_at(4000), 11.5);
        shared.progress().frames.store(4000, Ordering::Relaxed);
        assert_eq!(shared.position_secs(), 11.5);
        assert_eq!(shared.segments.lock().unwrap().len(), 1);
    }

    #[test]
    fn fade_headroom_uses_power_instead_of_summed_peaks() {
        // Normal material (mean square ~0.04 per deck) is never attenuated:
        // equal-power fades already keep the summed power constant.
        assert_eq!(bus_headroom(0.04, 0.04), 1.0);
        assert_eq!(bus_headroom(0.0, 0.0), 1.0);
        // Genuinely hot material is pulled towards the RMS ceiling, but the
        // reduction is small rather than the old 3–6 dB mid-fade sag.
        let gain = bus_headroom(0.36, 0.36);
        assert!(gain < 1.0);
        assert!((0.72f32.sqrt() * gain - BUS_RMS_CEILING).abs() < 1e-3);
        // The floor stops the bus from being muted.
        assert_eq!(bus_headroom(1.0, 1.0), BUS_MIN_GAIN);
        // Silence is never boosted.
        assert_eq!(bus_headroom(-0.0, 0.0), 1.0);
    }

    #[test]
    fn natural_fade_preserves_power_and_bypasses_dj_eq() {
        let shared = Shared::new();
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.fade_frames.store(1000, Ordering::Relaxed);
        shared.sample_rate.store(1000, Ordering::Relaxed);
        shared.set_fade_shape(0.5, FadeShape::Natural);
        for i in 0..=10 {
            shared.fade_clock.store(i * 100, Ordering::Relaxed);
            assert!(
                (shared.deck_gain(0).powi(2) + shared.deck_gain(1).powi(2) - 1.0).abs() < 0.001
            );
            assert_eq!(shared.deck_eq_db(1), (0.0, 0.0, 0.0));
            assert!((shared.fade_seconds_left() - (10 - i) as f32 / 10.0).abs() < 0.001);
        }
    }

    #[test]
    fn handoff_envelope_holds_the_outgoing_deck_until_the_handoff() {
        let shared = Shared::new();
        shared.active_deck.store(0, Ordering::Relaxed);
        shared.fade_from_deck.store(0, Ordering::Relaxed);
        shared.fade_start_frame.store(0, Ordering::Relaxed);
        shared.fade_frames.store(1000, Ordering::Relaxed);
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.set_fade_shape(0.7, FadeShape::Beat);

        // The outgoing deck is untouched until the planned handoff: a
        // beat-matched mix should not start dismantling it a quarter in.
        for clock in [0u64, 100, 350, 700] {
            shared.fade_clock.store(clock, Ordering::Relaxed);
            assert!(
                (shared.deck_gain(0) - 1.0).abs() < 1e-3,
                "clock={clock} out={}",
                shared.deck_gain(0)
            );
        }
        // The incoming deck rises from silence to its hold level under the
        // outgoing one, never above it.
        shared.fade_clock.store(0, Ordering::Relaxed);
        assert!(shared.deck_gain(1) < 1e-3, "incoming must start silent");
        shared.fade_clock.store(350, Ordering::Relaxed);
        assert!(shared.deck_gain(1) > 0.0);
        assert!(shared.deck_gain(1) <= INCOMING_HOLD_GAIN + 1e-3);
        shared.fade_clock.store(700, Ordering::Relaxed);
        assert!((shared.deck_gain(1) - INCOMING_HOLD_GAIN).abs() < 1e-3);

        // The fade then runs from the handoff to unity without a step.
        shared.fade_clock.store(850, Ordering::Relaxed);
        assert!(shared.deck_gain(0) < 0.999);
        assert!(shared.deck_gain(1) > INCOMING_HOLD_GAIN);
        shared.fade_clock.store(1000, Ordering::Relaxed);
        assert!(shared.deck_gain(0) < 1e-3);
        assert!((shared.deck_gain(1) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn crossfade_swaps_bass_at_the_handoff() {
        let shared = Shared::new();
        shared.active_deck.store(0, Ordering::Relaxed);
        shared.fade_from_deck.store(0, Ordering::Relaxed);
        shared.fade_start_frame.store(0, Ordering::Relaxed);
        shared.fade_frames.store(1000, Ordering::Relaxed);
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.set_fade_shape(0.7, FadeShape::Beat);

        // Before the handoff the outgoing deck keeps its bass and the incoming
        // one stays cut, even while it is already audible.
        for clock in [0u64, 500, 700] {
            shared.fade_clock.store(clock, Ordering::Relaxed);
            assert_eq!(shared.deck_bass_db(0), 0.0);
            assert_eq!(shared.deck_bass_db(1), BASS_CUT_DB);
        }
        // The swap itself is a short crossfade around the handoff: neither low
        // end is ever at full level together.
        shared.fade_clock.store(730, Ordering::Relaxed);
        let out_db = shared.deck_bass_db(0);
        let in_db = shared.deck_bass_db(1);
        assert!((out_db - BASS_CUT_DB * 0.5).abs() < 1e-3, "out {out_db}");
        assert!((in_db - BASS_CUT_DB * 0.5).abs() < 1e-3, "in {in_db}");

        shared.fade_clock.store(800, Ordering::Relaxed);
        assert!((shared.deck_bass_db(0) - BASS_CUT_DB).abs() < 1e-3);
        assert_eq!(shared.deck_bass_db(1), 0.0);
    }

    #[test]
    fn crossfade_carves_presence_only_after_the_handoff() {
        let shared = Shared::new();
        shared.active_deck.store(0, Ordering::Relaxed);
        shared.fade_from_deck.store(0, Ordering::Relaxed);
        shared.fade_start_frame.store(0, Ordering::Relaxed);
        shared.fade_frames.store(1000, Ordering::Relaxed);
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.set_fade_shape(0.7, FadeShape::Beat);

        // The incoming deck opens its top end early (it is still quiet), while
        // the outgoing presence stays intact until the handoff.
        shared.fade_clock.store(0, Ordering::Relaxed);
        let (_, out_mid, out_high) = shared.deck_eq_db(0);
        assert_eq!(out_mid, 0.0);
        assert_eq!(out_high, 0.0);
        let (_, in_mid, in_high) = shared.deck_eq_db(1);
        assert!((in_mid - MID_CUT_DB).abs() < 1e-3);
        assert!((in_high - HIGH_CUT_DB).abs() < 1e-3);

        shared.fade_clock.store(500, Ordering::Relaxed);
        let (_, out_mid, _) = shared.deck_eq_db(0);
        let (_, in_mid, in_high) = shared.deck_eq_db(1);
        assert_eq!(out_mid, 0.0, "the outgoing deck is held, not carved");
        assert_eq!(in_mid, 0.0);
        assert_eq!(in_high, 0.0);

        // The carve starts at the handoff and is complete at the handover.
        shared.fade_clock.store(900, Ordering::Relaxed);
        let (_, out_mid, _) = shared.deck_eq_db(0);
        assert!(out_mid < 0.0 && out_mid > MID_CUT_DB, "out mid {out_mid}");
        shared.fade_clock.store(1000, Ordering::Relaxed);
        let (_, out_mid, out_high) = shared.deck_eq_db(0);
        assert!((out_mid - MID_CUT_DB).abs() < 1e-3);
        assert!((out_high - HIGH_CUT_DB).abs() < 1e-3);
        let (_, in_mid, in_high) = shared.deck_eq_db(1);
        assert_eq!(in_mid, 0.0);
        assert_eq!(in_high, 0.0);
    }

    #[test]
    fn filter_cut_sweeps_the_outgoing_deck_instead_of_beat_matching() {
        let shared = Shared::new();
        shared.active_deck.store(0, Ordering::Relaxed);
        shared.fade_from_deck.store(0, Ordering::Relaxed);
        shared.fade_start_frame.store(0, Ordering::Relaxed);
        shared.fade_frames.store(1000, Ordering::Relaxed);
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.set_fade_shape(0.5, FadeShape::Filter);

        // The high-pass only touches the outgoing deck, and only in this mode.
        shared.fade_clock.store(0, Ordering::Relaxed);
        assert!((shared.deck_highpass_hz(0) - FILTER_CUT_START_HZ).abs() < 1e-3);
        assert_eq!(shared.deck_highpass_hz(1), 20.0);
        assert_eq!(shared.deck_eq_db(0), (0.0, 0.0, 0.0));
        assert_eq!(shared.deck_eq_db(1), (0.0, 0.0, 0.0));

        // The cutoff climbs monotonically to the top of the band.
        shared.fade_clock.store(500, Ordering::Relaxed);
        let mid = shared.deck_highpass_hz(0);
        assert!(mid > FILTER_CUT_START_HZ && mid < FILTER_CUT_END_HZ);
        shared.fade_clock.store(1000, Ordering::Relaxed);
        assert!((shared.deck_highpass_hz(0) - FILTER_CUT_END_HZ).abs() < 1.0);

        // The incoming deck enters halfway through; the outgoing one fades in
        // the last 30 % so the sweep does not end on a hard cut.
        shared.fade_clock.store(400, Ordering::Relaxed);
        assert_eq!(shared.deck_gain(1), 0.0);
        assert!((shared.deck_gain(0) - 1.0).abs() < 1e-3);
        shared.fade_clock.store(600, Ordering::Relaxed);
        assert!(shared.deck_gain(1) > 0.0);
        shared.fade_clock.store(1000, Ordering::Relaxed);
        assert!(shared.deck_gain(0) < 1e-3);
        assert!((shared.deck_gain(1) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn tempo_ramp_is_smooth_and_lands_exactly_on_both_ends() {
        assert!((ramp_value(1.05, 1.0, 0.0) - 1.05).abs() < 1e-5);
        assert!((ramp_value(1.05, 1.0, 1.0) - 1.0).abs() < 1e-5);
        let mid = ramp_value(1.05, 1.0, 0.5);
        assert!((mid - 1.025).abs() < 1e-5, "mid {mid}");
        // No overshoot outside the ramp.
        assert!((ramp_value(1.05, 1.0, -1.0) - 1.05).abs() < 1e-5);
        assert!((ramp_value(1.05, 1.0, 2.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn bass_eq_is_bypassed_outside_a_fade() {
        let shared = Shared::new();
        shared.active_deck.store(1, Ordering::Relaxed);
        shared.fade_active.store(false, Ordering::Relaxed);
        assert_eq!(shared.deck_bass_db(0), 0.0);
        assert_eq!(shared.deck_bass_db(1), 0.0);
    }

    #[test]
    fn handover_does_not_invert_deck_gains() {
        let shared = Shared::new();
        shared.fade_start_frame.store(0, Ordering::Relaxed);
        shared.fade_frames.store(1000, Ordering::Relaxed);
        shared.fade_from_deck.store(0, Ordering::Relaxed);
        shared.active_deck.store(0, Ordering::Relaxed);
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.fade_clock.store(1000, Ordering::Relaxed);
        // Flip the audible deck first, exactly like `promote_crossfade`, while
        // the fade flag is still set. The outgoing deck must stay silent.
        shared.active_deck.store(1, Ordering::Relaxed);
        assert!(shared.deck_gain(0) <= 0.001);
        assert!((shared.deck_gain(1) - 1.0).abs() < 0.001);
        // Clearing the fade then keeps the incoming deck at unity.
        shared.fade_active.store(false, Ordering::Relaxed);
        assert_eq!(shared.deck_gain(0), 0.0);
        assert_eq!(shared.deck_gain(1), 1.0);
    }

    #[test]
    fn natural_mix_keeps_both_channels_continuous_through_handoff() {
        // Run two uncorrelated tones through the actual stereo ring sources.
        let shared = Arc::new(Shared::new());
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        shared.set_volume_percent(100.0);
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.fade_from_deck.store(0, Ordering::Relaxed);
        shared.fade_frames.store(3000, Ordering::Relaxed);
        shared.set_fade_shape(0.5, FadeShape::Natural);
        let tone = |deck: u8, hz: f32| {
            let (mut ring, consumer) = Ring::new(8192);
            let samples: Vec<_> = (0..3200)
                .flat_map(|i| {
                    let value = 0.1 * (std::f32::consts::TAU * hz * i as f32 / 1000.0).sin();
                    [value, value]
                })
                .collect();
            ring.push_slice(&samples);
            let mut src = source(shared.clone(), &ring, consumer);
            src.deck = deck;
            (ring, src)
        };
        let (_a, mut out) = tone(0, 70.0_f32);
        let (_b, mut input) = tone(1, 130.0_f32);
        for block in 0..30 {
            let mut power = 0.0;
            for _ in 0..100 {
                let left = out.next().unwrap() + input.next().unwrap();
                let right = out.next().unwrap() + input.next().unwrap();
                assert!((left - right).abs() < 0.003);
                power += left * left;
            }
            if block > 0 {
                assert!(
                    (0.003..0.008).contains(&(power / 100.0)),
                    "block {block} power {}",
                    power / 100.0
                );
            }
        }
        assert!(shared.fade_done.load(Ordering::Acquire));
    }

    #[test]
    fn starved_incoming_freezes_the_fade_clock() {
        let shared = Arc::new(Shared::new());
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        shared.fade_active.store(true, Ordering::Relaxed);
        shared.fade_from_deck.store(0, Ordering::Relaxed);
        shared.active_deck.store(0, Ordering::Relaxed);
        shared.fade_frames.store(1000, Ordering::Relaxed);

        // The incoming deck has no audio: it underruns and marks the fade
        // starved instead of letting the outgoing fade into silence.
        let (ring, consumer) = Ring::new(4);
        ring.done.store(false, Ordering::Release);
        let mut incoming = source(shared.clone(), &ring, consumer);
        incoming.deck = 1;
        assert_eq!(incoming.next(), Some(0.0));
        assert!(shared.fade_starved.load(Ordering::Relaxed));

        // The clock deck keeps producing audio, but the envelope clock must not
        // advance while the incoming deck is starved.
        let (mut ring, consumer) = Ring::new(8);
        ring.done.store(false, Ordering::Release);
        ring.push_slice(&[1.0; 8]);
        let mut clock = source(shared.clone(), &ring, consumer);
        clock.deck = 0;
        let before = shared.fade_clock.load(Ordering::Relaxed);
        assert!(clock.next().is_some());
        assert_eq!(shared.fade_clock.load(Ordering::Relaxed), before);
    }

    #[test]
    fn inactive_deck_leaves_the_mixer_outside_a_crossfade() {
        let shared = Arc::new(Shared::new());
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        let (mut ring, consumer) = Ring::new(4);
        ring.push_slice(&[1.0; 4]);
        let mut source = source(shared.clone(), &ring, consumer);
        source.deck = 1;
        assert!(source.next().is_none());
        assert_eq!(ring.len(), 4, "inactive deck must not consume audio");
    }

    #[test]
    fn output_capacity_is_always_frame_aligned() {
        for channels in [1, 2, 6, 8] {
            for rate in [1, 11024, 44100, 48000, 192000] {
                let count = output_samples(rate, channels, BUFFER_MILLIS);
                assert!(count >= channels as usize);
                assert_eq!(count % channels as usize, 0);
            }
        }
    }

    #[test]
    fn play_does_not_resurrect_idle_or_failed_transport() {
        let shared = Shared::new();
        shared.set_paused(false);
        assert!(!shared.snapshot().playing);
        shared
            .transport
            .store(Transport::Failed as u8, Ordering::Relaxed);
        shared.set_paused(false);
        assert!(!shared.snapshot().playing);
        assert!(!shared.snapshot().ended);
        shared
            .transport
            .store(Transport::Paused as u8, Ordering::Relaxed);
        shared.set_paused(false);
        assert!(shared.snapshot().playing);
        shared.set_paused(true);
        assert!(!shared.snapshot().playing);
    }
}
