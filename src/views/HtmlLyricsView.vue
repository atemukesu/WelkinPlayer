<!--
  Copyright 2026 Atemukesu
  SPDX-License-Identifier: GPL-3.0-only
-->

<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { usePlayerStore } from "../stores/player";
import { useLyricsStore } from "../stores/lyrics";
import { useThemeStore } from "../stores/theme";
import { THEME_TOKEN_NAMES } from "../lib/theme";
import { currentTime, seekPercent, seekTo } from "../lib/audio";
import { invoke } from "../api";
import { isTauri } from "../lib/desktopLyric";
import {
  LYRICS_MESSAGE_SOURCE,
  buildLyricsDocument,
} from "../lib/lyricsHtml";
import type {
  LyricsBridgeLine,
  LyricsBridgeLyrics,
  LyricsBridgeProgress,
  LyricsBridgeSettings,
  LyricsBridgeTheme,
  LyricsBridgeTrack,
} from "../lib/lyricsHtml";
import type { View } from "../lib/app";
import type { Track } from "../stores/player";

const props = defineProps<{ returnView: View; html: string }>();
const emit = defineEmits<{ navigate: [view: View] }>();

const player = usePlayerStore();
const lyrics = useLyricsStore();
const theme = useThemeStore();

const frame = ref<HTMLIFrameElement | null>(null);

/** Theme tokens the page can use as CSS custom properties. */
const TOKEN_NAMES = [...THEME_TOKEN_NAMES, "accent", "accent-fg"] as const;

let ticker = 0;
/** Last theme snapshot, kept non-reactive so theme changes do not reload the iframe. */
let themeSnapshot = readTheme();

/**
 * Covers resolved to `data:` URLs, keyed by track identity.
 *
 * A sandboxed iframe has an opaque origin, so Tauri's `asset:` protocol and
 * parent-relative dev URLs are not reliable image sources inside it. The parent
 * reads the cached cover (or fetches the URL) and hands the page a data URL,
 * which the CSP already allows and which does not depend on origin.
 */
const coverCache = new Map<string, string>();
const coverResolving = new Set<string>();

function trackIdentity(track: Track): string {
  return [
    track.sourceId ?? "",
    track.path ?? "",
    track.coverHash ?? "",
    track.cover ? "1" : "0",
  ].join("\u0000");
}

function rememberCover(key: string, cover: string) {
  coverCache.set(key, cover);
  // Only the handful of most recent tracks can reasonably be revisited.
  while (coverCache.size > 16) {
    const oldest = coverCache.keys().next().value;
    if (oldest === undefined) break;
    coverCache.delete(oldest);
  }
}

function blobToDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : "");
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

/** Read the cached cover bytes, falling back to fetching the exposed URL. */
async function readCover(track: Track): Promise<string> {
  const url = track.cover ?? "";
  if (!url) return "";
  if (url.startsWith("data:")) return url;

  if (isTauri()) {
    try {
      if (track.coverHash) {
        const cached = await invoke<string | null>("get_cover", { hash: track.coverHash });
        if (cached) return cached;
      }
      if (track.path) {
        const cached = await invoke<string | null>("get_cached_cover", {
          sourceId: track.sourceId ?? "",
          path: track.path,
        });
        if (cached) return cached;
      }
    } catch {
      // Missing cache or browser preview; try the URL itself below.
    }
  }

  try {
    const response = await fetch(url);
    if (response.ok) return await blobToDataUrl(await response.blob());
  } catch {
    // Cross-origin/custom-protocol fetch may be unavailable; keep the URL.
  }
  return url;
}

function resolveCover(track: Track) {
  const key = trackIdentity(track);
  if (coverCache.has(key) || coverResolving.has(key)) return;
  coverResolving.add(key);
  void readCover(track)
    .then((cover) => rememberCover(key, cover))
    .finally(() => {
      coverResolving.delete(key);
      if (player.currentTrack && trackIdentity(player.currentTrack) === key) sendTrack();
    });
}

function frameWindow(): Window | null {
  return frame.value?.contentWindow ?? null;
}

function post(message: Record<string, unknown>) {
  frameWindow()?.postMessage({ source: "welkin", ...message }, "*");
}

function readTheme(): LyricsBridgeTheme {
  const style = typeof document === "undefined" ? null : getComputedStyle(document.documentElement);
  const tokens: Record<string, string> = {};
  for (const name of TOKEN_NAMES) {
    const value = style?.getPropertyValue(`--${name}`).trim() ?? "";
    if (value) tokens[name] = value;
  }
  return {
    id: theme.appliedPack?.id ?? "",
    mode: theme.mode,
    accent: theme.activeAccentId,
    tokens,
  };
}

function trackPayload(): LyricsBridgeTrack | null {
  const track = player.currentTrack;
  if (!track) return null;
  const key = trackIdentity(track);
  return {
    id: track.id,
    title: track.title,
    artist: track.artist,
    album: track.album,
    cover: coverCache.get(key) ?? track.cover ?? "",
    color: track.color ?? "",
    path: track.path ?? "",
    sourceId: track.sourceId ?? "",
    durationText: track.duration,
  };
}

function lyricsPayload(): LyricsBridgeLyrics {
  const lines: LyricsBridgeLine[] = lyrics.lines.map((line) => ({
    id: line.id,
    startTime: line.startTime,
    endTime: line.endTime,
    words: line.words.map((word) => ({
      word: word.word,
      startTime: word.startTime,
      endTime: word.endTime,
      ruby: word.ruby?.length
        ? word.ruby.map((span) => ({
            word: span.word,
            startTime: span.startTime,
            endTime: span.endTime,
          }))
        : undefined,
    })),
    translatedLyric: line.translatedLyric ?? "",
    romanLyric: line.romanLyric ?? "",
    isBG: Boolean(line.isBG),
    isDuet: Boolean(line.isDuet),
  }));
  return {
    status: lyrics.status,
    hasLyrics: lyrics.hasLyrics,
    suppressed: lyrics.suppressed,
    lines,
  };
}

function settingsPayload(): LyricsBridgeSettings {
  const settings = lyrics.classic;
  return {
    lineSize: settings.lineSize,
    translationSize: settings.translationSize,
    lineSpacing: settings.lineSpacing,
    translate: settings.translate,
    ruby: settings.ruby,
    fontWeight: settings.fontWeight,
    fontFamilies: [...settings.fontFamilies],
  };
}

function progressPayload(position: number): LyricsBridgeProgress {
  return {
    isPlaying: player.isPlaying,
    position,
    duration: player.duration,
    progress: player.progress,
    bufferedProgress: player.bufferedProgress,
    volume: player.volume,
    muted: player.muted,
    repeat: player.repeat,
    shuffle: player.shuffle,
    orderLocked: player.orderLocked,
    activeIndex: lyrics.activeIndex,
    activeIndices: [...lyrics.activeIndices],
    outputRate: player.outputRate,
  };
}

function sendTrack() {
  const track = player.currentTrack;
  if (track) resolveCover(track);
  post({ type: "track", track: trackPayload() });
}

function sendLyrics() {
  post({ type: "lyrics", lyrics: lyricsPayload() });
}

function sendTheme() {
  post({ type: "theme", theme: readTheme() });
}

function sendSettings() {
  post({ type: "settings", settings: settingsPayload() });
}

function sendProgress(position = player.position) {
  post({ type: "progress", progress: progressPayload(position) });
}

function sendAll() {
  sendTrack();
  sendLyrics();
  sendTheme();
  sendSettings();
  sendProgress();
}

/**
 * Keep the lyrics store's active-line calculation in step with the playback
 * clock. The default player normally drives this, but it is unmounted while the
 * custom page is showing. The page receives `position` and derives per-word
 * sweep progress itself.
 */
function tick() {
  const seconds = currentTime();
  if (Number.isFinite(seconds) && seconds > 0) lyrics.sync(seconds);
  sendProgress(Number.isFinite(seconds) ? seconds : player.position);
}

function applyCommand(command: string, value: unknown) {
  switch (command) {
    case "close":
      emit("navigate", props.returnView);
      break;
    case "toggle":
      void player.togglePlayback();
      break;
    case "play":
      void player.setPlaying(true);
      break;
    case "pause":
      void player.setPlaying(false);
      break;
    case "next":
      void player.next();
      break;
    case "previous":
      void player.previous();
      break;
    case "seek": {
      const seconds = Number(value);
      if (Number.isFinite(seconds)) seekTo(seconds);
      break;
    }
    case "seek-progress": {
      const percent = Number(value);
      if (Number.isFinite(percent)) seekPercent(percent);
      break;
    }
    case "volume": {
      const volume = Number(value);
      if (Number.isFinite(volume)) player.setVolume(Math.min(100, Math.max(0, volume)));
      break;
    }
    case "mute":
      player.toggleMute();
      break;
    case "shuffle": {
      if (typeof value === "boolean") void player.setShuffle(value);
      else void player.toggleShuffle();
      break;
    }
    case "repeat":
      void player.cycleRepeat();
      break;
  }
}

function onMessage(event: MessageEvent) {
  if (event.source !== frameWindow()) return;
  const data = event.data as
    | { source?: string; type?: string; command?: string; value?: unknown }
    | null;
  if (!data || data.source !== LYRICS_MESSAGE_SOURCE) return;
  if (data.type === "ready") {
    sendAll();
    return;
  }
  if (data.type === "command" && typeof data.command === "string") {
    applyCommand(data.command, data.value);
  }
}

/** Escape closes the page even when the iframe does not have focus. */
function onKeydown(event: KeyboardEvent) {
  if (event.key !== "Escape") return;
  event.preventDefault();
  emit("navigate", props.returnView);
}

const srcDoc = computed(() => buildLyricsDocument(props.html, themeSnapshot));

watch(
  () => player.currentTrack,
  () => sendTrack(),
);

/**
 * The default player is unmounted, so it cannot load lyrics for a new track.
 * Mirror its track watcher here to keep `lyrics.lines` populated.
 */
watch(
  () => {
    const track = player.currentTrack;
    return track?.path ? `${track.sourceId ?? ""}::${track.path}` : "";
  },
  () => {
    void lyrics.loadForTrack(player.currentTrack ?? undefined).catch(() => {});
  },
  { immediate: true },
);

watch(
  () => [lyrics.lines, lyrics.status, lyrics.hasLyrics],
  () => sendLyrics(),
);

watch(
  () => [theme.appliedPack?.id, theme.mode, theme.activeAccentId],
  () => {
    themeSnapshot = readTheme();
    sendTheme();
  },
);

watch(
  () => [
    lyrics.classic.lineSize,
    lyrics.classic.translationSize,
    lyrics.classic.lineSpacing,
    lyrics.classic.translate,
    lyrics.classic.ruby,
    lyrics.classic.fontWeight,
    lyrics.classic.fontFamilies,
  ],
  () => sendSettings(),
  { deep: true },
);

onMounted(() => {
  window.addEventListener("message", onMessage);
  window.addEventListener("keydown", onKeydown);
  ticker = window.setInterval(tick, 100);
});

onBeforeUnmount(() => {
  window.removeEventListener("message", onMessage);
  window.removeEventListener("keydown", onKeydown);
  window.clearInterval(ticker);
  ticker = 0;
});
</script>

<template>
  <div class="fixed inset-0 z-50 overflow-hidden bg-bg text-fg">
    <iframe
      ref="frame"
      :srcdoc="srcDoc"
      title="Custom lyrics page"
      class="h-full w-full border-0"
      sandbox="allow-scripts"
      @load="sendAll"
    />
  </div>
</template>
