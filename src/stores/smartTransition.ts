/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

/**
 * Smart-transition store.
 *
 * Holds the analysis summaries/progress for the playlists the user has opened
 * and bridges them to two systems:
 *
 * * the shared profile holds the analysis pointer, not playback preferences;
 * * the native queue determines which adjacent pairs need transition plans.
 */

import { computed, ref, shallowRef, watch } from "vue";
import { defineStore } from "pinia";
import { listen } from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { invoke } from "../api";
import { useProfileStore, tracksForPaths } from "./profile";
import { usePlayerStore } from "./player";
import { trackKey } from "../lib/sources";
import {
  analyzePlaylist,
  cancelSmartTransition,
  deleteSmartTransition,
  loadSmartTransition,
  loadTransitionPlans,
  type AnalysisProgress,
  type MixMode,
  type PlaybackTransition,
  type SmartTransitionSummary,
  type SmartTrackInput,
  type TrackStage,
} from "../lib/smartTransition";
import type { Playlist, SmartTransitionMeta } from "../lib/profile";

/**
 * The on/off switch is a per-device playback preference, not profile data.
 * Syncing it made every toggle rewrite the shared playlist (order + pointer),
 * which raced with the cloud document and showed playlist-sync conflicts.
 * The analysed document is still shared; only this bit stays local.
 */
const ENABLED_STORAGE_KEY = "welkin-smart-transition-enabled";

function readEnabledMap(): Record<string, boolean> {
  try {
    const raw = localStorage.getItem(ENABLED_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return {};
    const result: Record<string, boolean> = {};
    for (const [id, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (value === true) result[id] = true;
    }
    return result;
  } catch {
    return {};
  }
}

function writeEnabledMap(value: Record<string, boolean>): void {
  try {
    localStorage.setItem(ENABLED_STORAGE_KEY, JSON.stringify(value));
  } catch {
    // Quota or private mode: the in-memory map still works this session.
  }
}

interface ProgressState {
  done: number;
  total: number;
  phase: AnalysisProgress["phase"];
  index: number;
  trackKey: string | null;
  trackTitle: string | null;
  stage: TrackStage | "pending";
  bytesDone: number | null;
  bytesTotal: number | null;
}

/** Live status of one playlist entry during (or after) an analysis. */
export type TrackState =
  | "pending"
  | "downloading"
  | "analyzing"
  | "cached"
  | "done"
  | "skipped";

/** Byte progress of one track download. */
export interface TrackDownloadState {
  done: number;
  total: number | null;
}

export const useSmartTransitionStore = defineStore("smartTransition", () => {
  const profile = useProfileStore();
  const player = usePlayerStore();

  const summaries = ref<Record<string, SmartTransitionSummary>>({});
  const progress = ref<Record<string, ProgressState>>({});
  const trackStates = ref<Record<string, Record<string, TrackState>>>({});
  const downloads = ref<Record<string, Record<string, TrackDownloadState>>>({});
  const running = ref<Record<string, boolean>>({});
  const cancelling = ref<Record<string, boolean>>({});
  const loading = ref<Record<string, boolean>>({});
  const errors = ref<Record<string, string | null>>({});
  /** Playlists whose switch is on for this device only. */
  const enabled = ref<Record<string, boolean>>(readEnabledMap());

  function isEnabled(playlistId: string): boolean {
    return enabled.value[playlistId] === true;
  }

  function setEnabled(playlistId: string, value: boolean) {
    if (isEnabled(playlistId) === value) return;
    const next = { ...enabled.value };
    if (value) next[playlistId] = true;
    else delete next[playlistId];
    enabled.value = next;
    writeEnabledMap(next);
  }

  let unlisten: UnlistenFn[] = [];
  let listening: Promise<void> | null = null;

  /** Subscribe once to the Rust progress and partial-result events. */
  function ensureListener(): Promise<void> {
    if (listening) return listening;
    listening = Promise.all([
      listen<AnalysisProgress>("smart-transition:progress", (event) => {
        const payload = event.payload;
        if (!payload?.playlistId) return;
        const previous = progress.value[payload.playlistId];
        // Per-track stage events carry the track's *index*, not the number of
        // finished tracks, and several tracks run concurrently. Only the
        // aggregate progress events (no track key) may move the counters, so
        // the bars never jump backwards.
        const liveTrack = payload.trackKey !== null && payload.trackKey !== undefined;
        progress.value = {
          ...progress.value,
          [payload.playlistId]: {
            done: liveTrack ? (previous?.done ?? payload.done) : payload.done,
            total: liveTrack ? (previous?.total ?? payload.total) : payload.total,
            phase: payload.phase,
            index: payload.index,
            trackKey: payload.trackKey,
            trackTitle: payload.trackTitle,
            stage: payload.stage,
            bytesDone: payload.bytesDone ?? null,
            bytesTotal: payload.bytesTotal ?? null,
          },
        };
        if (payload.trackKey && payload.trackKey.length > 0) {
          const stage = payload.stage;
          if (
            stage === "downloading" &&
            payload.bytesDone !== null &&
            payload.bytesDone !== undefined
          ) {
            setDownload(
              payload.playlistId,
              payload.trackKey,
              payload.bytesDone,
              payload.bytesTotal ?? null,
            );
          }
          if (
            stage === "downloading" ||
            stage === "analyzing" ||
            stage === "cached" ||
            stage === "done" ||
            stage === "skipped"
          ) {
            setTrackState(payload.playlistId, payload.trackKey, stage);
          }
          // The bytes are only meaningful while the track is downloading.
          if (stage !== "downloading") {
            clearDownload(payload.playlistId, payload.trackKey);
          }
        }
      }),
      listen<SmartTransitionSummary>("smart-transition:partial", (event) => {
        const payload = event.payload;
        if (!payload?.playlistId) return;
        // Guard against a late snapshot overwriting the finished document of
        // the same run (both share a revision).
        const current = summaries.value[payload.playlistId];
        if (
          payload.incomplete &&
          current &&
          !current.incomplete &&
          current.revision >= payload.revision
        ) {
          return;
        }
        // Live snapshots are shown as they arrive; they are marked incomplete
        // and never update the profile pointer, so they cannot be applied or
        // used for playback until the analysis finishes.
        summaries.value = { ...summaries.value, [payload.playlistId]: payload };
        applySummaryStates(payload.playlistId, payload);
      }),
    ])
      .then((stops) => {
        unlisten = stops;
      })
      .catch((error) => {
        console.warn("[welkin] smart-transition listener failed", error);
        listening = null;
      });
    return listening;
  }

  function isBusy(playlistId: string): boolean {
    return running.value[playlistId] === true;
  }

  function isCancelling(playlistId: string): boolean {
    return cancelling.value[playlistId] === true;
  }

  function summaryFor(playlistId: string): SmartTransitionSummary | null {
    return summaries.value[playlistId] ?? null;
  }

  function progressFor(playlistId: string): ProgressState | null {
    return progress.value[playlistId] ?? null;
  }

  function errorFor(playlistId: string): string | null {
    return errors.value[playlistId] ?? null;
  }

  function trackStatesFor(playlistId: string): Record<string, TrackState> {
    return trackStates.value[playlistId] ?? {};
  }

  function downloadsFor(playlistId: string): Record<string, TrackDownloadState> {
    return downloads.value[playlistId] ?? {};
  }

  function setDownload(playlistId: string, key: string, done: number, total: number | null) {
    const current = downloads.value[playlistId] ?? {};
    downloads.value = {
      ...downloads.value,
      [playlistId]: { ...current, [key]: { done, total } },
    };
  }

  function clearDownload(playlistId: string, key: string) {
    const current = downloads.value[playlistId];
    if (!current || !(key in current)) return;
    const next = { ...current };
    delete next[key];
    downloads.value = { ...downloads.value, [playlistId]: next };
  }

  function setTrackState(playlistId: string, key: string, state: TrackState) {
    const current = trackStates.value[playlistId];
    if (current?.[key] === state) return;
    trackStates.value = {
      ...trackStates.value,
      [playlistId]: { ...(current ?? {}), [key]: state },
    };
  }

  /** Seed per-track states from a stored/partial summary. */
  function applySummaryStates(playlistId: string, summary: SmartTransitionSummary) {
    const current = { ...(trackStates.value[playlistId] ?? {}) };
    for (const track of summary.tracks) {
      // A live stage always wins over the stored status.
      if (current[track.key] === "downloading" || current[track.key] === "analyzing") continue;
      current[track.key] = track.status === "skipped" ? "skipped" : "done";
    }
    trackStates.value = { ...trackStates.value, [playlistId]: current };
  }

  function clearError(playlistId: string) {
    if (!errors.value[playlistId]) return;
    errors.value = { ...errors.value, [playlistId]: null };
  }

  /** Resolve a playlist's entries to playable tracks and `sourceId::path` keys. */
  function resolvedTracks(playlist: Playlist) {
    const tracks = tracksForPaths(playlist.tracks, player.tracks);
    const entries = new Map<string, string>();
    const inputs: SmartTrackInput[] = [];
    const orderKeys: string[] = [];
    playlist.tracks.forEach((entry, index) => {
      const track = tracks[index];
      const key = trackKey(track);
      if (!track?.path || !key) {
        orderKeys.push(entry);
        return;
      }
      inputs.push({ key, title: track.title });
      orderKeys.push(key);
      if (!entries.has(key)) entries.set(key, entry);
      // Older saved orders may still contain the profile key; accept it too.
      if (!entries.has(entry)) entries.set(entry, entry);
    });
    return { inputs, entries, orderKeys };
  }

  /** Load the stored summary, updating the profile pointer when it is ready. */
  const pending = new Map<string, Promise<SmartTransitionSummary | null>>();
  function load(playlistId: string) {
    if (isBusy(playlistId)) return Promise.resolve(summaryFor(playlistId));
    const current = pending.get(playlistId);
    if (current) return current;
    const request = readSummary(playlistId).finally(() => pending.delete(playlistId));
    pending.set(playlistId, request);
    return request;
  }

  async function readSummary(playlistId: string): Promise<SmartTransitionSummary | null> {
    loading.value = { ...loading.value, [playlistId]: true };
    try {
      const summary = await loadSmartTransition(playlistId);
      if (summary) {
        summaries.value = { ...summaries.value, [playlistId]: summary };
        applySummaryStates(playlistId, summary);
        // A partial snapshot is only resumable context; it must not mark the
        // playlist as analysed or flip an existing badge to ready.
        if (summary.incomplete) return summary;
        const playlist = profile.playlists.find((item) => item.id === playlistId);
        if (playlist) {
          const previous = playlist.smartTransition;
          const next: SmartTransitionMeta = {
            // Preserve deprecated switch/order fields from older documents so
            // merely loading never rewrites the cloud profile.
            ...previous,
            file: summary.file,
            algorithmVersion: summary.algorithmVersion,
            updatedAt: summary.updatedAt,
            // Opening the dialog must not clear a stale marker: the stored
            // document still describes the pre-edit track list.
            status: previous?.status === "stale" ? "stale" : "ready",
          };
          // Loading is a read: only push a profile op when the pointer really
          // changed (e.g. another device produced a newer document). Opening a
          // playlist or its dialog must never enqueue a cloud write by itself.
          if (JSON.stringify(previous) !== JSON.stringify(next)) {
            profile.updatePlaylist(playlistId, { smartTransition: next });
          }
        }
      }
      return summary;
    } catch (error) {
      console.warn("[welkin] failed to load smart transition", error);
      return null;
    } finally {
      loading.value = { ...loading.value, [playlistId]: false };
    }
  }

  /** Run (or re-run) the analysis. Cached tracks are not decoded again. */
  async function analyze(playlistId: string): Promise<SmartTransitionSummary | null> {
    await pending.get(playlistId);
    await ensureListener();
    const playlist = profile.playlists.find((item) => item.id === playlistId);
    if (!playlist || isBusy(playlistId)) return null;
    const { inputs, orderKeys } = resolvedTracks(playlist);
    if (inputs.length === 0) {
      errors.value = { ...errors.value, [playlistId]: "no-playable-tracks" };
      return null;
    }
    const previous = summaries.value[playlistId]?.previousOrder;
    running.value = { ...running.value, [playlistId]: true };
    cancelling.value = { ...cancelling.value, [playlistId]: false };
    clearError(playlistId);
    // Reset the live statuses, seeding any already-analysed tracks so a resume
    // shows them as complete before the backend echoes them back.
    trackStates.value = { ...trackStates.value, [playlistId]: {} };
    downloads.value = { ...downloads.value, [playlistId]: {} };
    const existing = summaries.value[playlistId];
    if (existing?.incomplete) applySummaryStates(playlistId, existing);
    progress.value = {
      ...progress.value,
      [playlistId]: {
        done: 0,
        total: inputs.length,
        phase: "analyzing",
        index: 0,
        trackKey: null,
        trackTitle: null,
        stage: "pending",
        bytesDone: null,
        bytesTotal: null,
      },
    };
    try {
      const summary = await analyzePlaylist(playlistId, playlist.name, inputs, {
        previousOrder: previous && previous.length > 0 ? previous : orderKeys,
      });
      summaries.value = { ...summaries.value, [playlistId]: summary };
      applySummaryStates(playlistId, summary);
      const current = profile.playlists.find((item) => item.id === playlistId) ?? playlist;
      profile.updatePlaylist(playlistId, {
        smartTransition: {
          ...current.smartTransition,
          file: summary.file,
          algorithmVersion: summary.algorithmVersion,
          updatedAt: summary.updatedAt,
          status: "ready",
        },
      });
      return summary;
    } catch (error) {
      // A user cancellation is not an error: the partial snapshot emitted so
      // far stays visible and can be resumed later.
      if (cancelling.value[playlistId]) return null;
      const message = error instanceof Error ? error.message : String(error);
      errors.value = { ...errors.value, [playlistId]: message };
      return null;
    } finally {
      running.value = { ...running.value, [playlistId]: false };
      cancelling.value = { ...cancelling.value, [playlistId]: false };
      downloads.value = { ...downloads.value, [playlistId]: {} };
    }
  }

  async function cancel(playlistId: string): Promise<void> {
    if (!running.value[playlistId] || cancelling.value[playlistId]) return;
    cancelling.value = { ...cancelling.value, [playlistId]: true };
    try {
      await cancelSmartTransition(playlistId);
    } catch (error) {
      cancelling.value = { ...cancelling.value, [playlistId]: false };
      console.warn("[welkin] failed to cancel smart transition", error);
    }
  }

  /**
   * Turn transitions on for this device. The shared playlist order is left
   * untouched: the queue and the visible list follow the analysed order while
   * the switch is on, so enabling never writes the profile to the cloud.
   */
  function enable(playlistId: string): boolean {
    const playlist = profile.playlists.find((item) => item.id === playlistId);
    const summary = summaries.value[playlistId];
    if (!playlist || !summary || summary.incomplete) return false;
    setEnabled(playlistId, true);
    return true;
  }

  /**
   * Turn transitions off for this device. The playlist was never reordered in
   * the profile, so there is nothing to restore and no cloud write to make.
   */
  async function disable(playlistId: string): Promise<boolean> {
    const playlist = profile.playlists.find((item) => item.id === playlistId);
    if (!playlist) return false;
    setEnabled(playlistId, false);
    return true;
  }

  /** Delete the stored document and its profile pointer. */
  async function remove(playlistId: string): Promise<void> {
    try {
      await deleteSmartTransition(playlistId);
    } catch (error) {
      console.warn("[welkin] failed to delete smart transition", error);
    }
    delete options.value[playlistId];
    try { localStorage.setItem(storageKey, JSON.stringify(options.value)); } catch { /* Session only. */ }
    const next = { ...summaries.value };
    delete next[playlistId];
    summaries.value = next;
    const nextStates = { ...trackStates.value };
    delete nextStates[playlistId];
    trackStates.value = nextStates;
    const nextDownloads = { ...downloads.value };
    delete nextDownloads[playlistId];
    downloads.value = nextDownloads;
    const nextProgress = { ...progress.value };
    delete nextProgress[playlistId];
    progress.value = nextProgress;
    const playlist = profile.playlists.find((item) => item.id === playlistId);
    setEnabled(playlistId, false);
    if (playlist?.smartTransition) {
      profile.updatePlaylist(playlistId, { smartTransition: undefined });
    }
  }

  interface Preferences {
    mode: MixMode;
    sort: boolean;
    excluded: string[];
  }

  const defaults: Preferences = { mode: "natural", sort: false, excluded: [] };
  const options = ref<Record<string, Preferences>>({});
  const storageKey = "welkin-mix-preferences";
  try {
    const saved = JSON.parse(localStorage.getItem(storageKey) ?? "{}");
    for (const [id, pref] of Object.entries(saved as Record<string, Preferences>)) {
      if (pref && ["natural", "smart", "dj"].includes(pref.mode) && Array.isArray(pref.excluded)) {
        options.value[id] = { mode: pref.mode, sort: pref.sort === true, excluded: pref.excluded };
      }
    }
  } catch { /* Invalid local settings use the safe defaults. */ }

  function preferences(id: string): Preferences {
    return options.value[id] ?? defaults;
  }

  function configure(id: string, patch: Partial<Preferences>) {
    options.value[id] = { ...preferences(id), ...patch };
    try { localStorage.setItem(storageKey, JSON.stringify(options.value)); } catch { /* Session only. */ }
  }

  function pairKey(from: string, to: string) {
    return JSON.stringify([from, to]);
  }

  function togglePair(id: string, key: string) {
    const excluded = new Set(preferences(id).excluded);
    if (excluded.has(key)) excluded.delete(key);
    else excluded.add(key);
    configure(id, { excluded: [...excluded] });
  }

  const liveStatus = ref<"off" | "loading" | "active" | "ordinary" | "error">("off");
  // Queue snapshots also arrive on every pause and handoff. Replan only for
  // changes to adjacency, configuration or the underlying analysis.
  const schedule = computed(() => {
    const id = player.playlistId;
    if (!id) return "";
    const meta = profile.playlists.find(p => p.id === id)?.smartTransition;
    return JSON.stringify([id, player.queueId, player.queueKeys(), player.orderLocked, player.repeat,
      isEnabled(id), meta?.status, meta?.updatedAt, preferences(id), summaryFor(id)?.revision]);
  });
  // Mark only the two scheduled transitions touching the current queue slot.
  const installed = shallowRef<PlaybackTransition[]>([]);
  const cues = computed(() => {
    const index = player.queueIndex;
    const keys = player.queueKeys();
    const duration = player.duration;
    if (!installed.value.length || index < 0 || !keys[index] || duration <= 0 || player.repeat === "one") return [];
    const loop = player.repeat === "all";
    const previous = keys[index - 1] ?? (loop ? keys[keys.length - 1] : undefined);
    const next = keys[index + 1] ?? (loop ? keys[0] : undefined);
    const incoming = installed.value.find(p => p.from === previous && p.to === keys[index]);
    const outgoing = installed.value.find(p => p.from === keys[index] && p.to === next);
    const points = [];
    if (incoming) points.push({ kind: "mixIn", seconds: incoming.inAt });
    if (outgoing) points.push({
      kind: "mixOut",
      seconds: outgoing.outAt,
    });
    return points.filter(p => p.seconds >= 0 && p.seconds < duration)
      .map(p => ({ ...p, percent: 100 * p.seconds / duration }));
  });

  let appliedQueue: number | undefined;
  watch(schedule, async (_, __, onCleanup) => {
    let valid = true;
    onCleanup(() => { valid = false; });
    const id = player.playlistId;
    if (!id) {
      installed.value = [];
      appliedQueue = undefined;
      liveStatus.value = "off";
      return;
    }
    const queueId = player.queueId;
    const keys = player.queueKeys();
    const install = (plans: PlaybackTransition[]) =>
      invoke<boolean>("playback_set_transition_plans", { queueId, keys, plans });
    const pref = preferences(id);
    const enabled = isEnabled(id) && profile.playlists.find(p => p.id === id)?.smartTransition?.status === "ready";
    // Keep the installed status visible while replacing plans for the same queue.
    if (!enabled || appliedQueue !== queueId) {
      installed.value = [];
      liveStatus.value = enabled ? "loading" : "off";
    }
    if (!enabled) appliedQueue = undefined;
    try {
      if (enabled && !summaryFor(id)) {
        liveStatus.value = "loading";
        await load(id);
        if (!valid) return;
      }
      const summary = summaryFor(id);
      const usable = enabled && summary && !summary.incomplete;
      const order = usable && pref.sort ? summary.order : null;
      if (!!order !== player.orderLocked) {
        await invoke("playback_reorder", { queueId, order });
        return; // New snapshot will plan the resulting queue.
      }
      if (!usable || keys.length < 2 || player.repeat === "one") {
        installed.value = [];
        await install([]);
        if (valid && enabled) liveStatus.value = usable ? "ordinary" : "error";
        return;
      }
      const excluded = new Set(pref.excluded);
      const orderKeys = player.repeat === "all" ? [...keys, keys[0]] : keys;
      const plans = await loadTransitionPlans(id, orderKeys, pref.mode);
      if (!valid) return;
      const active = plans.filter(p => !excluded.has(pairKey(p.from, p.to)));
      if (await install(active) && valid) {
        installed.value = active;
        appliedQueue = queueId;
        liveStatus.value = active.length ? "active" : "ordinary";
      }
    } catch (error) {
      if (!valid) return;
      installed.value = [];
      liveStatus.value = "error";
      console.warn("[welkin] failed to schedule transitions", error);
      await install([]).catch(() => {});
    }
  }, { immediate: true });

  const enabledCount = computed(
    () => profile.playlists.filter((item) => isEnabled(item.id)).length,
  );

  function dispose() {
    unlisten.forEach((stop) => stop());
    unlisten = [];
    listening = null;
  }

  return {
    summaries,
    progress,
    trackStates,
    downloads,
    running,
    cancelling,
    loading,
    enabledCount,
    isEnabled,
    ensureListener,
    isBusy,
    isCancelling,
    summaryFor,
    progressFor,
    trackStatesFor,
    downloadsFor,
    errorFor,
    clearError,
    load,
    analyze,
    cancel,
    enable,
    disable,
    remove,
    preferences,
    configure,
    pairKey,
    togglePair,
    liveStatus,
    cues,
    dispose,
  };
});
