/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

import { computed, ref, watch } from "vue";
import { defineStore } from "pinia";
import { invoke } from "../api";
import { i18n } from "../i18n";
import { requestMeteredPlayback } from "../lib/meteredPlayback";
import { sourceProfileId, trackKey, splitTrackKey } from "../lib/sources";
import { pushToast } from "../lib/toast";
import { useCacheStore } from "./cache";
import { useNetworkStore } from "./network";
import { useSourcesStore } from "./sources";

/**
 * Player store — a *mirror* of the Rust playback context.
 *
 * The queue, shuffle/repeat, track selection and every next/previous/play
 * decision now live in Rust (`playback::context::PlaybackContext`). This store
 * keeps only the UI-facing state and forwards intent through the `playback_*`
 * Tauri commands. Rust pushes the authoritative snapshot back on the
 * `playback:changed` event, which {@link applySnapshot} mirrors here. This is
 * what lets playback (and the Android MediaSession) keep working when the
 * webview is backgrounded or killed: the store holds no decision logic.
 */

const VOLUME_STORAGE_KEY = "welkin-volume";
const MUTED_STORAGE_KEY = "welkin-muted";
const DEFAULT_VOLUME = 100;
const RATE_STORAGE_KEY = "welkin-playback-rate";
const DEFAULT_RATE = 1;
/** Bounds offered by the UI; the engine clamps to its own stretcher range. */
export const MIN_RATE = 0.5;
export const MAX_RATE = 2;
const SHUFFLE_STORAGE_KEY = "welkin-shuffle";
const REPEAT_STORAGE_KEY = "welkin-repeat";
export type RepeatMode = "off" | "all" | "one";

/** Snapshot pushed by Rust on every context change. */
export interface PlaybackSnapshot {
  /** Track keys (`sourceId::path`) of the active, possibly-shuffled queue. */
  queue: string[];
  /** Index of the current item within `queue`, or -1 when nothing is queued. */
  queueIndex: number;
  shuffle: boolean;
  repeat: RepeatMode;
  hasTrack: boolean;
  currentSourceId: string | null;
  currentPath: string | null;
  isPlaying: boolean;
  /** Queue pinned to the analysed smart-transition order; shuffle is ignored. */
  orderLocked: boolean;
  queueId: number;
  playlistId: string | null;
  previewing: boolean;
  beforeSort: string[] | null;
}

/** Live smart-transition state pushed on `playback:transition`. */
export interface TransitionStatus {
  active: boolean;
  /** `idle` only appears on the clearing event; active states are the others. */
  phase: "idle" | "preparing" | "crossfading";
  /** Envelope progress, 0..1. Zero while preparing. */
  progress: number;
  /** Track key of the outgoing deck. */
  from: string;
  /** Track key of the incoming deck. */
  to: string;
  /** Fade length in seconds. */
  blendSecs: number;
  /** Seconds until the fade starts; zero once it is running. */
  startsIn: number;
  secondsLeft: number;
}

/** Restore the locally saved output volume, falling back to the default. */
function readStoredVolume(): number {
  const raw = localStorage.getItem(VOLUME_STORAGE_KEY);
  // A missing key reads back as `null`; Number(null) is 0, which would wrongly
  // present the first launch as muted, so check for absence explicitly.
  if (raw === null) return DEFAULT_VOLUME;
  const stored = Number(raw);
  return Number.isFinite(stored) && stored >= 0 && stored <= 100 ? stored : DEFAULT_VOLUME;
}

/** Restore the locally saved playback rate, falling back to normal speed. */
function readStoredRate(): number {
  const raw = localStorage.getItem(RATE_STORAGE_KEY);
  if (raw === null) return DEFAULT_RATE;
  const stored = Number(raw);
  return Number.isFinite(stored) && stored >= MIN_RATE && stored <= MAX_RATE ? stored : DEFAULT_RATE;
}

export interface Track {
  id: number;
  title: string;
  artist: string;
  album: string;
  duration: string;
  color: string;
  /** Path inside its source, used to fetch metadata, covers and the stream. */
  path?: string;
  /** Id of the source this track was read from. */
  sourceId?: string;
  /** Display name of the source (kept denormalized for the UI). */
  sourceName?: string;
  /** Source last-modified timestamp, used to bust the cover image cache. */
  modified?: string | null;
  /**
   * Source creation time (WebDAV `creationdate`), when the server reports it.
   * Used for date-added sorting; falls back to `modified`.
   */
  created?: string | null;
  /** Cover thumbnail URL (asset protocol), once resolved. */
  cover?: string;
  /** Hex cache id of the cover thumbnail, for native media controls. */
  coverHash?: string;
  /** Whether metadata has already been loaded from cache or the network. */
  metaLoaded?: boolean;
  /** Whether a metadata fetch was attempted and returned nothing (no retry UI). */
  metaFailed?: boolean;
  /** Whether the on-disk cache has already been consulted for this track. */
  assetsHydrated?: boolean;
  /**
   * True for a synced profile entry this device cannot resolve to a real file
   * (e.g. a playlist created on another device). Such rows are display-only:
   * they carry no `path`/`sourceId`, so they are never queued or streamed.
   */
  unavailable?: boolean;
  /** Original profile key (`sourceProfileId::path`) of a placeholder track. */
  profileKey?: string;
  /**
   * Folder that contains the file, relative to its source root (`""` for a
   * root-level file). Shown next to the source name so identical songs coming
   * from two folders/sources can be told apart instead of looking duplicated.
   */
  folder?: string;
  /**
   * Human-readable locations of other files with the same name and byte size.
   * These are real copies (e.g. the same album uploaded twice, or a downloaded
   * copy next to its cloud original); they are shown, never hidden.
   */
  duplicates?: string[];
}

function formatClock(seconds: number): string {
  const total = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

/** Build a minimal placeholder track for a key the library has not loaded yet. */
function placeholderFromKey(key: string): Track | null {
  const split = splitTrackKey(key);
  if (!split.path) return null;
  const name = split.path.split("/").pop() ?? split.path;
  return {
    id: -1,
    title: name,
    artist: "",
    album: "",
    duration: "",
    color: "",
    sourceId: split.sourceId,
    path: split.path,
  };
}

export const usePlayerStore = defineStore("player", () => {
  const tracks = ref<Track[]>([]);
  /** The active, possibly-shuffled queue, mirrored from Rust. */
  const queue = ref<Track[]>([]);
  /** Kept in sync with `queue` for API compatibility; Rust owns the real order. */
  const baseQueue = ref<Track[]>([]);
  const queueIndex = ref(-1);
  const shuffle = ref(localStorage.getItem(SHUFFLE_STORAGE_KEY) === "1");
  /** True while the queue is pinned to a smart-transition order. */
  const orderLocked = ref(false);
  const queueId = ref(0);
  const playlistId = ref<string | null>(null);
  const previewing = ref(false);
  const beforeSort = ref<string[] | null>(null);
  /** Live smart-transition state; `null` when nothing is mixing. */
  const transition = ref<TransitionStatus | null>(null);
  const repeat = ref<RepeatMode>(localStorage.getItem(REPEAT_STORAGE_KEY) === "all" ? "all" : localStorage.getItem(REPEAT_STORAGE_KEY) === "one" ? "one" : "off");

  const currentTrack = ref<Track | null>(null);
  const isPlaying = ref(false);
  /** Playback position as a percentage (drives the progress sliders). */
  const progress = ref(0);
  /** End of the buffered range containing the current position, as a percentage. */
  const bufferedProgress = ref(0);
  /** Playback position in seconds. */
  const position = ref(0);
  /** Track length in seconds, once the media element reports it. */
  const duration = ref(0);
  const volume = ref(readStoredVolume());
  const muted = ref(localStorage.getItem(MUTED_STORAGE_KEY) === "1");
  const playbackRate = ref(readStoredRate());
  /** Native sample rate of the loaded file (Hz), 0 when idle. */
  const sampleRate = ref(0);
  /** Rate the engine actually processes at: min(file, device). */
  const workRate = ref(0);
  /** Rate the output stream is currently opened at (the quality picker's target). */
  const outputRate = ref(0);

  /** Last snapshot from Rust, re-applied when `tracks` resolves new metadata. */
  let lastSnapshot: PlaybackSnapshot | null = null;

  // Persist the output volume/mute locally so each launch starts where the
  // previous one left off (mirrors the theme/accent localStorage pattern).
  // The watcher also clamps, so no code path can ever store a value outside 0-100.
  watch(volume, (value) => {
    const clamped = Number.isFinite(value) ? Math.min(100, Math.max(0, value)) : DEFAULT_VOLUME;
    if (clamped !== value) {
      volume.value = clamped;
      return;
    }
    localStorage.setItem(VOLUME_STORAGE_KEY, String(clamped));
  });
  watch(muted, (value) => localStorage.setItem(MUTED_STORAGE_KEY, value ? "1" : "0"));
  watch(playbackRate, (value) => {
    const clamped = Number.isFinite(value) ? Math.min(MAX_RATE, Math.max(MIN_RATE, value)) : DEFAULT_RATE;
    if (clamped !== value) {
      playbackRate.value = clamped;
      return;
    }
    localStorage.setItem(RATE_STORAGE_KEY, String(clamped));
  });
  watch(shuffle, (value) => localStorage.setItem(SHUFFLE_STORAGE_KEY, value ? "1" : "0"));
  watch(repeat, (value) => localStorage.setItem(REPEAT_STORAGE_KEY, value));

  // Re-resolve a queued/playing track once the library loads the real metadata
  // for a key that previously only had a placeholder.
  watch(
    () => tracks.value.length,
    () => {
      if (lastSnapshot) applySnapshot(lastSnapshot);
    },
  );

  const currentIndex = computed(() => {
    if (queue.value.length === 0) return currentTrack.value ? 1 : 0;
    return queueIndex.value >= 0 ? queueIndex.value + 1 : (currentTrack.value ? tracks.value.findIndex((track) => trackKey(track) === trackKey(currentTrack.value)) + 1 : 0);
  });
  const hasTrack = computed(() => currentTrack.value !== null);
  const elapsedTime = computed(() => formatClock(position.value));
  const totalTime = computed(() =>
    duration.value > 0 ? formatClock(duration.value) : currentTrack.value?.duration ?? "--:--",
  );
  const remainingTime = computed(() =>
    duration.value > 0 ? formatClock(Math.max(0, duration.value - position.value)) : totalTime.value,
  );
  /** Metadata for the deck that is entering, resolved from the live queue. */
  const transitionNext = computed<Track | null>(() => {
    const key = transition.value?.to;
    if (!key) return null;
    return queue.value.find((track) => trackKey(track) === key) ?? placeholderFromKey(key);
  });

  /**
   * Mirror the live crossfade state. The backend only emits while a smart
   * transition is preparing or actively mixing, plus one clearing event.
   */
  function applyTransition(status: TransitionStatus) {
    transition.value = status.active ? status : null;
  }

  /**
   * Mirror a Rust `playback:changed` snapshot into the store. Track *metadata*
   * is resolved from the local library when present, so the UI can show titles
   * and covers; unknown keys fall back to a placeholder.
   */
  function applySnapshot(snapshot: PlaybackSnapshot) {
    lastSnapshot = snapshot;
    queueId.value = snapshot.queueId;
    playlistId.value = snapshot.playlistId;
    previewing.value = snapshot.previewing;
    beforeSort.value = snapshot.beforeSort;
    if (snapshot.orderLocked !== orderLocked.value) orderLocked.value = snapshot.orderLocked;
    if (snapshot.shuffle !== shuffle.value) shuffle.value = snapshot.shuffle;
    if (snapshot.repeat !== repeat.value) repeat.value = snapshot.repeat;
    queueIndex.value = snapshot.queueIndex;
    queue.value = snapshot.queue
      .map((key) => tracks.value.find((track) => trackKey(track) === key) ?? placeholderFromKey(key))
      .filter((track): track is Track => track !== null);
    baseQueue.value = queue.value;
    isPlaying.value = snapshot.isPlaying;
    if (snapshot.currentSourceId && snapshot.currentPath) {
      const key = `${snapshot.currentSourceId}::${snapshot.currentPath}`;
      currentTrack.value =
        tracks.value.find((track) => trackKey(track) === key) ?? placeholderFromKey(key);
    } else {
      currentTrack.value = null;
    }
  }

  function resolveIndex(track: Track): number {
    const key = trackKey(track);
    if (!key) return -1;
    return queue.value.findIndex((item) => trackKey(item) === key);
  }

  /** Push the whole library listing (used by UI that lists tracks to play). */
  function setTracks(nextTracks: Track[]) {
    tracks.value = [...nextTracks];
  }

  /** Serialize the play queue as stable track keys, for persistence. */
  function queueKeys(): string[] {
    return queue.value
      .map((track) => trackKey(track))
      .filter((key): key is string => !!key);
  }

  /**
   * Whether a queued track can play without spending mobile data: either it is
   * fully cached, or it lives in a local (non-WebDAV) source.
   */
  function isOfflinePlayable(track: Track): boolean {
    const key = trackKey(track);
    if (key && useCacheStore().isCached(key)) return true;
    const sources = useSourcesStore().sources;
    const source = sources.find((item) => item.id === track.sourceId || sourceProfileId(item) === track.sourceId);
    return source?.kind === "local";
  }

  /**
   * Identity of a queue's *contents* (not the playing index or shuffle order),
   * so re-starting the same list does not ask again while a different list does.
   * An authorized queue must be confirmed only once per selection.
   */
  function queueSignature(items: Track[]): string {
    return items
      .map((item) => trackKey(item))
      .filter((key): key is string => !!key)
      .sort()
      .join("\n");
  }

  /** The queue contents the user already allowed to play on mobile data. */
  let authorizedQueue: { full: string; effective: string; cachedOnly: boolean } | null = null;

  interface QueueAuthorization {
    /** Whether playback must be restricted to cached/local tracks. */
    cachedOnly: boolean;
    /** True when the current queue must be replaced with a narrowed one. */
    rebuild: boolean;
  }

  /**
   * Gate a cloud queue on a metered connection. Returns the policy to apply, or
   * `null` when the user cancelled. Every *new* queue is confirmed once; the
   * same list (or the cached subset it was narrowed to) is remembered so
   * switching tracks inside it does not ask again. The actual filtering happens
   * in Rust (`playback_set_queue` with `cachedOnly`), which owns playback and
   * must enforce the choice even after the webview is backgrounded.
   */
  async function authorizeQueue(items: Track[]): Promise<QueueAuthorization | null> {
    if (!useNetworkStore().metered) return { cachedOnly: false, rebuild: false };
    const signature = queueSignature(items);
    const allOffline = items.every(isOfflinePlayable);
    const known = authorizedQueue;
    if (known && (signature === known.full || signature === known.effective)) {
      if (!known.cachedOnly) return { cachedOnly: false, rebuild: false };
      return { cachedOnly: true, rebuild: !allOffline };
    }
    if (allOffline) {
      authorizedQueue = { full: signature, effective: signature, cachedOnly: false };
      return { cachedOnly: false, rebuild: false };
    }
    const offline = items.filter(isOfflinePlayable);
    const choice = await requestMeteredPlayback({ total: items.length, offline: offline.length });
    if (choice === "cancel") return null;
    if (choice === "cached") {
      if (offline.length === 0) {
        pushToast("warning", i18n.global.t("playback.metered.noCached"));
        return null;
      }
      authorizedQueue = { full: signature, effective: queueSignature(offline), cachedOnly: true };
      return { cachedOnly: true, rebuild: true };
    }
    authorizedQueue = { full: signature, effective: signature, cachedOnly: false };
    return { cachedOnly: false, rebuild: false };
  }

  /**
   * Replace the Rust queue and start playing it. `cachedOnly` is enforced by
   * the backend, which drops cloud tracks that are not fully cached.
   */
  async function startQueue(items: Track[], track: Track, cachedOnly = false, origin?: string, smartOrder?: string[]) {
    const keys = items.map((item) => trackKey(item)).filter((key): key is string => !!key);
    const startKey = trackKey(track) ?? undefined;
    try {
      await invoke("playback_set_queue", { keys, startKey, cachedOnly, playlistId: origin, smartOrder });
    } catch (error) {
      console.warn("[welkin] playback_set_queue failed", error);
    }
  }

  /** Start a track while preserving the exact context it was chosen from. */
  async function playInQueue(items: Track[], track: Track, origin?: string, smartOrder?: string[]) {
    if (track.unavailable) return;
    const valid = items.filter((item) => item.path);
    if (valid.length === 0) return;
    const authorized = await authorizeQueue(valid);
    if (!authorized) return;
    await startQueue(valid, track, authorized.cachedOnly, origin, smartOrder);
  }

  /**
   * Queue tracks to play immediately after the current one ("Play next").
   *
   * The backend de-duplicates: a track already in the queue is moved after the
   * current item instead of appearing twice. On a metered connection the same
   * cloud/cache prompt as starting a queue is shown, but the existing queue's
   * authorization is left untouched.
   */
  async function playNextTracks(items: Track[]) {
    const valid = items.filter((item) => !item.unavailable && item.path);
    if (valid.length === 0) return;
    let targets = valid;
    if (useNetworkStore().metered && !valid.every(isOfflinePlayable)) {
      const offline = valid.filter(isOfflinePlayable);
      const choice = await requestMeteredPlayback({ total: valid.length, offline: offline.length });
      if (choice === "cancel") return;
      if (choice === "cached") {
        if (offline.length === 0) {
          pushToast("warning", i18n.global.t("playback.metered.noCached"));
          return;
        }
        targets = offline;
      }
    }
    const keys = targets
      .map((item) => trackKey(item))
      .filter((key): key is string => !!key);
    if (keys.length === 0) return;
    try {
      await invoke("playback_play_next", { keys });
    } catch (error) {
      console.warn("[welkin] playback_play_next failed", error);
    }
  }

  async function previewTransition(plan: import("../lib/smartTransition").PlaybackTransition | null) {
    if (plan) {
      const pair = [plan.from, plan.to].map(key => tracks.value.find(t => trackKey(t) === key));
      if (!pair[0] || !pair[1]) throw new Error("Missing preview track");
      if (useNetworkStore().metered && !pair.every(t => t && isOfflinePlayable(t))) {
        const choice = await requestMeteredPlayback({ total: 2, offline: 0 });
        if (choice !== "all") return;
      }
    }
    await invoke("playback_preview_transition", { plan });
  }

  /** Select a track by its identity, finding its index in the current queue. */
  async function selectTrack(track: Track) {
    if (track.unavailable) return;
    const items = queue.value.length > 0 ? queue.value : [track];
    const authorized = await authorizeQueue(items);
    if (!authorized) return;
    if (authorized.rebuild) {
      await startQueue(items, track, authorized.cachedOnly, playlistId.value ?? undefined);
      return;
    }
    const index = resolveIndex(track);
    if (index < 0) return;
    try {
      await invoke("playback_select", { index });
    } catch (error) {
      console.warn("[welkin] playback_select failed", error);
    }
  }

  async function toggleShuffle() {
    if (orderLocked.value) return;
    if (repeat.value === "one") {
      // The Rust context mirrors the frontend's cycle semantics: leaving
      // repeat-one also clears shuffle. Request the cycle first; if the result is
      // still repeat-one the UI shows it as off+shuffle as appropriate.
    }
    try {
      await invoke("playback_toggle_shuffle");
    } catch (error) {
      console.warn("[welkin] playback_toggle_shuffle failed", error);
    }
  }

  async function cycleRepeat() {
    try {
      await invoke("playback_cycle_repeat");
    } catch (error) {
      console.warn("[welkin] playback_cycle_repeat failed", error);
    }
  }

  async function setShuffle(on: boolean) {
    if (orderLocked.value) return;
    try {
      await invoke("playback_set_shuffle", { on });
    } catch (error) {
      console.warn("[welkin] playback_set_shuffle failed", error);
    }
  }

  /** Advance to the next track (Rust honours repeat-one / repeat-all / end). */
  async function next() {
    try {
      await invoke("playback_next");
    } catch (error) {
      console.warn("[welkin] playback_next failed", error);
    }
  }

  /** Go to the previous track. */
  async function previous() {
    try {
      await invoke("playback_previous");
    } catch (error) {
      console.warn("[welkin] playback_previous failed", error);
    }
  }

  async function togglePlayback() {
    const track = currentTrack.value;
    if (!track) return;
    if (!isPlaying.value) {
      const items = queue.value.length > 0 ? queue.value : [track];
      const authorized = await authorizeQueue(items);
      if (!authorized) return;
      if (authorized.rebuild) {
        await startQueue(items, track, authorized.cachedOnly, playlistId.value ?? undefined);
        return;
      }
    }
    try {
      await invoke("playback_toggle");
    } catch (error) {
      console.warn("[welkin] playback_toggle failed", error);
    }
  }

  async function setPlaying(value: boolean) {
    if (value) {
      const track = currentTrack.value;
      if (!track) return;
      const items = queue.value.length > 0 ? queue.value : [track];
      const authorized = await authorizeQueue(items);
      if (!authorized) return;
      if (authorized.rebuild) {
        await startQueue(items, track, authorized.cachedOnly, playlistId.value ?? undefined);
        return;
      }
    }
    try {
      await invoke(value ? "playback_play" : "playback_pause");
    } catch (error) {
      console.warn("[welkin] playback play/pause failed", error);
    }
  }

  /** Restore a persisted queue + position into the Rust context. */
  async function restoreQueue(keys: string[], index: number, currentKey?: string, origin?: string | null, original?: string[] | null): Promise<boolean> {
    if (keys.length === 0) return false;
    try {
      const ok = await invoke<boolean>("playback_restore", {
        keys,
        index,
        currentKey: currentKey ?? null,
        playlistId: origin,
        beforeSort: original,
      });
      return ok;
    } catch (error) {
      console.warn("[welkin] playback_restore failed", error);
      return false;
    }
  }

  // --- UI-facing transport state set by the audio layer (position/duration) ---

  function setPosition(seconds: number) {
    position.value = Number.isFinite(seconds) && seconds > 0 ? seconds : 0;
    progress.value = duration.value > 0 ? Math.min(100, (position.value / duration.value) * 100) : 0;
  }

  function setDuration(seconds: number) {
    duration.value = Number.isFinite(seconds) && seconds > 0 ? seconds : 0;
    setPosition(position.value);
  }

  function setBufferedProgress(value: number) {
    bufferedProgress.value = Number.isFinite(value) ? Math.min(100, Math.max(0, value)) : 0;
  }

  function setRates(fileRate: number, workRate_: number, outputRate_ = 0) {
    sampleRate.value = Number.isFinite(fileRate) && fileRate > 0 ? Math.round(fileRate) : 0;
    workRate.value = Number.isFinite(workRate_) && workRate_ > 0 ? Math.round(workRate_) : 0;
    if (Number.isFinite(outputRate_) && outputRate_ > 0) outputRate.value = Math.round(outputRate_);
  }

  function setVolume(value: number) {
    volume.value = Number.isFinite(value) ? Math.min(100, Math.max(0, value)) : volume.value;
  }

  function setPlaybackRate(value: number) {
    playbackRate.value = Number.isFinite(value) ? Math.min(MAX_RATE, Math.max(MIN_RATE, value)) : playbackRate.value;
  }

  function toggleMute() {
    muted.value = !muted.value;
  }

  /** Merge a partial update into one track (metadata / cover arrive later). */
  function updateTrack(id: number, patch: Partial<Track>) {
    const track = tracks.value.find((item) => item.id === id);
    if (!track) return;
    Object.assign(track, patch);
    if (currentTrack.value && currentTrack.value.id === id) {
      currentTrack.value = { ...currentTrack.value, ...patch };
    }
  }

  /** Merge asynchronous metadata by stable source/path identity. */
  function updateTrackByKey(key: string, patch: Partial<Track>) {
    const track = tracks.value.find((item) => trackKey(item) === key);
    if (track) Object.assign(track, patch);
    if (currentTrack.value && trackKey(currentTrack.value) === key) {
      currentTrack.value = { ...currentTrack.value, ...patch };
    }
    for (const item of queue.value) {
      if (trackKey(item) === key) Object.assign(item, patch);
    }
  }

  /** Merge many partial updates in a single pass. */
  function updateTracks(patches: Array<{ id: number; patch: Partial<Track> }>) {
    if (patches.length === 0) return;
    const byId = new Map(tracks.value.map((track) => [track.id, track]));
    for (const { id, patch } of patches) {
      const track = byId.get(id);
      if (track) Object.assign(track, patch);
      if (currentTrack.value && currentTrack.value.id === id) {
        currentTrack.value = { ...currentTrack.value, ...patch };
      }
    }
  }

  return {
    tracks,
    queue,
    baseQueue,
    queueIndex,
    shuffle,
    orderLocked,
    repeat,
    transition,
    currentTrack,
    isPlaying,
    progress,
    bufferedProgress,
    position,
    duration,
    volume,
    muted,
    playbackRate,
    sampleRate,
    workRate,
    outputRate,
    currentIndex,
    hasTrack,
    elapsedTime,
    totalTime,
    remainingTime,
    transitionNext,
    applySnapshot,
    applyTransition,
    setTracks,
    queueKeys,
    restoreQueue,
    updateTrack,
    updateTrackByKey,
    updateTracks,
    togglePlayback,
    setPlaying,
    setPosition,
    setDuration,
    setBufferedProgress,
    setRates,
    setVolume,
    setPlaybackRate,
    toggleMute,
    next,
    previous,
    selectTrack,
    playInQueue,
    playNextTracks,
    previewTransition,
    playlistId,
    queueId,
    previewing,
    beforeSort,
    toggleShuffle,
    cycleRepeat,
    setShuffle,
  };
});
