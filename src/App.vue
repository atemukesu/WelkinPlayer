<!--
 Copyright 2026 Atemukesu
 SPDX-License-Identifier: GPL-3.0-only
-->

<script setup lang="ts">
import { computed, defineAsyncComponent, onMounted, onUnmounted, ref, watch, watchEffect } from "vue";
import { useI18n } from "vue-i18n";
import { describeError, invoke } from "./api";
import { listen } from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { initAudio, resumeAt, cancelResumeExcept } from "./lib/audio";
import { initEqualizer } from "./lib/equalizer";
import { initEffects } from "./lib/effects";
import { initLimiter } from "./lib/limiter";
import { annualAvailable } from "./lib/annual";
import type { View } from "./lib/app";
import { albumKey, primaryArtist } from "./lib/grouping";
import { trackKey } from "./lib/sources";
import { flushReadings, loadReadings } from "./lib/readings";
import { useLibrary } from "./composables/useLibrary";
import { startDesktopLyrics, stopDesktopLyrics } from "./composables/useDesktopLyrics";
import { startMediaControl, stopMediaControl } from "./lib/mediaControl";

/** The floating lyrics layer must never be able to break app boot. */
function bootDesktopLyrics() {
  try {
    startDesktopLyrics();
  } catch (error) {
    console.warn("[welkin] desktop lyrics failed to start", error);
  }
}

/** OS media controls are best-effort; a failure must not break app boot. */
function bootMediaControl() {
  try {
    startMediaControl();
  } catch (error) {
    console.warn("[welkin] media controls failed to start", error);
  }
}
import { pushToast } from "./lib/toast";
import { usePlayerStore } from "./stores/player";
import type { Track, PlaybackSnapshot, TransitionStatus } from "./stores/player";
import { useSourcesStore } from "./stores/sources";
import { useProfileStore } from "./stores/profile";
import { useSmartTransitionStore } from "./stores/smartTransition";
import { usePlaybackStore } from "./stores/playback";
import { useLyricsStore } from "./stores/lyrics";
import { useMetadataStore } from "./stores/metadata";
import { useNetworkStore } from "./stores/network";
import { useCacheStore } from "./stores/cache";
import { useLicenseStore } from "./stores/license";
import { useWindowBehaviorStore } from "./stores/windowBehavior";
import { useUpdateStore } from "./stores/update";
import { useThemeStore } from "./stores/theme";
import AppNavigation from "./components/AppNavigation.vue";
import QueuePanel from "./components/QueuePanel.vue";
import PlayerBar from "./components/PlayerBar.vue";
import AudioQualityModal from "./components/AudioQualityModal.vue";
import SoundSettings from "./components/SoundSettings.vue";
import MeteredPlaybackModal from "./components/MeteredPlaybackModal.vue";
import SetupWizard from "./components/SetupWizard.vue";
import ToastStack from "./components/ToastStack.vue";
import UpdateModal from "./components/UpdateModal.vue";
import ProfileConflictDialog from "./components/ProfileConflictDialog.vue";
import LibraryView from "./views/LibraryView.vue";
import PlayerView from "./views/PlayerView.vue";
import HtmlLyricsView from "./views/HtmlLyricsView.vue";
import SettingsView from "./views/SettingsView.vue";
import SponsorView from "./views/SponsorView.vue";
import TracksView from "./views/TracksView.vue";
import FavoritesView from "./views/FavoritesView.vue";
import StatsView from "./views/StatsView.vue";
import DownloadingView from "./views/DownloadingView.vue";
import DownloadedView from "./views/DownloadedView.vue";
import GroupedLibraryView from "./views/GroupedLibraryView.vue";
import CategoriesView from "./views/CategoriesView.vue";
import SourcesView from "./views/SourcesView.vue";
import SourceBrowserView from "./views/SourceBrowserView.vue";
import PlaylistsView from "./views/PlaylistsView.vue";
import PlaylistEditorView from "./views/PlaylistEditorView.vue";
import LyricsEditorView from "./views/LyricsEditorView.vue";
import TrackEditorView from "./views/TrackEditorView.vue";
import TrackInfoView from "./views/TrackInfoView.vue";
import SourceConfigView from "./views/SourceConfigView.vue";
import ThemesView from "./views/ThemesView.vue";

const AnnualView = defineAsyncComponent(() => import("./views/AnnualView.vue"));
const AmllPlayerView = defineAsyncComponent(() => import("./views/AmllPlayerView.vue"));

const { t, locale } = useI18n();
const player = usePlayerStore();
const sources = useSourcesStore();
const profile = useProfileStore();
// Keep the queue scheduler alive even when the playlist page is unmounted.
useSmartTransitionStore();
const playback = usePlaybackStore();
const lyrics = useLyricsStore();
const metadata = useMetadataStore();
const network = useNetworkStore();
const cache = useCacheStore();
const license = useLicenseStore();
const windowBehavior = useWindowBehaviorStore();
const update = useUpdateStore();
const appearance = useThemeStore();
const { loadingLibrary, refreshing, friendlyError, loadCachedLibrary, loadRemoteLibrary, refreshLibrary, downloadTrackMetadata } = useLibrary();
const view = ref<View>(getViewFromHash());
const showAnnual = ref(annualAvailable());
let annualTimer: number;
function refreshAnnual() {
  window.clearTimeout(annualTimer);
  const now = new Date();
  showAnnual.value = annualAvailable(now);
  if (!showAnnual.value && view.value === "annual") closeOverlay();
  const midnight = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
  annualTimer = window.setTimeout(refreshAnnual, midnight.getTime() - now.getTime());
}
onMounted(() => {
  refreshAnnual();
  window.addEventListener("focus", refreshAnnual);
  document.addEventListener("visibilitychange", refreshAnnual);
});
onUnmounted(() => {
  window.clearTimeout(annualTimer);
  window.removeEventListener("focus", refreshAnnual);
  document.removeEventListener("visibilitychange", refreshAnnual);
});
/** Views that sit on top of the current page as overlays and must not replace `baseView`. */
const OVERLAY_VIEWS: ReadonlySet<View> = new Set(["player", "track-info", "lyrics-edit", "track-edit", "sponsor", "annual"]);
const baseView = ref<View>(OVERLAY_VIEWS.has(view.value) ? "library" : view.value);
const sidebarCollapsed = ref(localStorage.getItem("welkin-sidebar-collapsed") === "1");
const downloadingTrackId = ref<number | null>(null);
const booted = ref(false);
const playlistFilter = ref<string | null>(null);
const artistFilter = ref<string | null>(null);
const albumFilter = ref<string | null>(null);
const sourceFilter = ref<string | null>(null);
const browseSourceId = ref<string | null>(null);
const sourceConfigReturn = ref<View>("sources");
const editingPlaylist = ref<string | null>(null);
const editingLyricsTrack = ref<Track | null>(null);
const editingTrack = ref<Track | null>(null);
const viewingTrack = ref<Track | null>(null);
const showQueue = ref(false);
/** Whether the AMLL full-screen player should be open. */
const amllActive = computed(() => view.value === "player" && !!player.currentTrack && lyrics.useAmll);
/** A pack's single-file HTML lyrics page replaces the default player (not AMLL). */
const customLyricsHtml = computed(() =>
  lyrics.useAmll ? "" : (appearance.appliedPack?.lyricsHtml ?? ""),
);
/** Stays true until AmllPlayerView finishes its slide-out, then it unmounts. */
const amllMounted = ref(false);
watch(amllActive, (active) => { if (active) amllMounted.value = true; }, { immediate: true });
let restoringPlayback = false;
let lastPositionSavedAt = 0;
/** Once the user starts playback, a late cloud resume point must be ignored. */
let userTookOver = false;
/** Signature of the resume point already applied, to avoid redundant re-seeks. */
let resumeSignature = "";
/** Track key already resumed; later progress writes must not re-trigger it. */
let resumedKey = "";
/** Local-only safety-net cadence (ms) for periodic progress writes while playing. */
const POSITION_SAVE_INTERVAL_MS = 30_000;

/** Listener for the Rust `playback:changed` snapshot that mirrors into the store. */
let unlistenPlayback: UnlistenFn | null = null;
/** Listener for live smart-transition progress. */
let unlistenTransition: UnlistenFn | null = null;

// The full-screen player, track-info, the track editors and the sponsor view are
// overlays that sit on top of whatever page was open, so they must not change
// `baseView`; everything else (including the folder browser) becomes the
// underlying page when opened. Keeping the underlying page mounted preserves its
// scroll position and the source browser's current folder across the overlay.
watch(view, (next) => { if (!OVERLAY_VIEWS.has(next)) baseView.value = next; });

// Reload the library shortly after a source is added, removed or reconfigured,
// so configuring a source in Settings takes effect without a manual refresh.
let sourceReloadTimer = 0;
watch(() => sources.revision, () => {
  if (!booted.value || profile.firstRun || !sources.hasSources) return;
  window.clearTimeout(sourceReloadTimer);
  sourceReloadTimer = window.setTimeout(() => void loadRemoteLibrary({ silent: true }), 400);
});
watchEffect(() => { document.documentElement.lang = locale.value; localStorage.setItem("welkin-locale", locale.value); });

/** Minimum time (ms) the inline splash stays visible so its reveal can play and a fast boot doesn't flash it. */
const SPLASH_MIN_MS = 3000;
/** Dismisses the static splash screen inlined in index.html once the app is ready. */
function dismissSplash() {
  const splash = document.getElementById("splash");
  if (!splash) return;
  const elapsed = Date.now() - (window.__welkinSplashStart ?? Date.now());
  window.setTimeout(() => {
    splash.classList.add("splash-out");
    // The fade is 420ms; remove the node after it ends, with a timeout as a fallback.
    splash.addEventListener("transitionend", () => splash.remove(), { once: true });
    window.setTimeout(() => splash.remove(), 800);
  }, Math.max(0, SPLASH_MIN_MS - elapsed));
}
// Reveal the app and fade the splash out once bootstrap() has finished hydrating.
watch(booted, (ready) => { if (ready) dismissSplash(); });

watch(() => trackKey(player.currentTrack), (key) => { if (booted.value && key && player.isPlaying) profile.recordPlay(key); });

// The playing track's metadata is wanted immediately, regardless of visibility.
// Rust-created placeholders all use id=-1, so use the stable source/path key
// to ensure every newly selected track gets a metadata request.
watch(() => trackKey(player.currentTrack), () => metadata.request(player.currentTrack));

// Resume the last track/position once the playback state and library are ready.
// The local copy lands first; the authoritative remote copy may arrive later.
// Keep accepting it until the user starts playing, then ignore any late reply
// so it cannot yank playback out from under them.
//
// The play queue and selection now live in Rust: we hand the persisted queue to
// `player.restoreQueue`, which pushes it into the Rust context via
// `playback_restore`. Rust mirrors the result back through `playback:changed`,
// which fills the store (currentTrack, queue, isPlaying, …). We only apply the
// *resume position* here, which `audio.ts` clamps once the track's real
// duration is known.
watch(
  [() => playback.ready, () => player.tracks.length, () => playback.path, () => playback.position],
  () => {
    if (userTookOver || !playback.ready || player.tracks.length === 0 || player.isPlaying) return;
    const stored = playback.path;
    if (!stored) return;
    // Once this track has been resumed, further position updates come from our
    // own progress saving (or a duplicate copy of the same state); re-applying
    // them would seek back a second time. A zero position is not a resume, so it
    // may still be replaced by the authoritative copy that arrives later.
    if (stored === resumedKey) return;
    const track = findTrackByKey(stored);
    if (!track) return;
    const signature = `${stored}|${Math.round(playback.position)}`;
    if (signature === resumeSignature) return;
    resumeSignature = signature;
    if (playback.position > 0) resumedKey = stored;
    restoringPlayback = true;
    // Prefer the saved play queue so the exact playlist/context resumes; fall
    // back to just the track when no queue was stored (older state).
    if (playback.queue.length > 0) {
      void player.restoreQueue(playback.queue, playback.queueIndex, stored, playback.playlistId, playback.beforeSort);
    } else if (track) {
      void player.playInQueue([track], track);
    }
    const position = playback.position;
    // Hand the saved position to `audio.ts`, which applies it once the load
    // reports the real duration and clamps it into range. The key pins it to
    // this track so a later switch cannot inherit it.
    resumeAt(position, stored);
    window.setTimeout(() => { restoringPlayback = false; }, 1200);
  },
);

/** Resolve a stored playback key to its track. */
function findTrackByKey(key: string): Track | undefined {
  return player.tracks.find((item) => trackKey(item) === key);
}

// Persist the playback position: on track changes, on pause/seek/hide/exit, and
// as a low-frequency safety net while audio keeps playing.
function savePlaybackPosition(force = false) {
  const key = trackKey(player.currentTrack);
  if (!booted.value || restoringPlayback || !key) return;
  lastPositionSavedAt = Date.now();
  playback.record(key, player.position);
  if (force) void playback.flush();
}
function savePlaybackPositionOnLeave() { savePlaybackPosition(true); void flushReadings(); }
function onVisibilityChange() { if (document.visibilityState === "hidden") savePlaybackPosition(true); }

watch(() => trackKey(player.currentTrack), (key) => {
  if (!booted.value || restoringPlayback || !key) return;
  lastPositionSavedAt = Date.now();
  playback.record(key, 0);
  // A track change invalidates a restore playhead that belongs to the previous
  // track; the new track must start from the beginning.
  cancelResumeExcept(key);
});
watch(() => player.position, (position, previous) => {
  if (!booted.value || restoringPlayback) return;
  // A large jump between two timeupdate samples means the user seeked; save it
  // right away instead of waiting for the periodic safety net.
  const jumped = typeof previous === "number" && Math.abs(position - previous) > 2;
  if (!jumped && Date.now() - lastPositionSavedAt < POSITION_SAVE_INTERVAL_MS) return;
  savePlaybackPosition();
});
watch(() => player.isPlaying, (playing) => {
  if (playing) {
    // The user took over before a slow cloud reply landed: keep their state and
    // make sure a later reply cannot override it.
    userTookOver = true;
    playback.lockRemote();
    return;
  }
  if (!booted.value || restoringPlayback) return;
  savePlaybackPosition(true);
});

// Persist the play queue whenever its contents or current position change, so
// the playlist a track was started from survives the next launch.
watch([() => player.queue, () => player.queueIndex], () => {
  if (!booted.value || restoringPlayback || player.queue.length === 0) return;
  playback.recordQueue(player.queueKeys(), player.queueIndex, player.playlistId, player.beforeSort);
});

function getViewFromHash(): View { const route = window.location.hash.slice(1); return route === "settings" || route === "themes" || route === "sponsor" || route === "player" || route === "tracks" || route === "favorites" || route === "stats" || (route === "annual" && annualAvailable()) || route === "categories" || route === "artists" || route === "albums" || route === "sources" || route === "source-config" || route === "source-browser" || route === "playlists" || route === "playlist-new" || route === "lyrics-edit" || route === "track-edit" || route === "track-info" || route === "downloading" || route === "downloaded" ? route : "library"; }
/** Remember which page opened the theme manager so Back returns there. */
const themeReturnView = ref<View>("settings");
function openThemeView(from?: View) { const current = from ?? baseView.value; themeReturnView.value = current === "themes" ? "settings" : current; setView("themes"); }
function closeThemeView() { setView(themeReturnView.value); }
function setView(nextView: View) { view.value = nextView; window.location.hash = nextView === "library" ? "" : nextView; }
function clearCollectionFilters() { playlistFilter.value = null; artistFilter.value = null; albumFilter.value = null; sourceFilter.value = null; }
function navigate(nextView: View) { if (nextView === "annual" && !annualAvailable()) return; clearCollectionFilters(); setView(nextView); }
/** Open the full-screen player without disturbing the page (and its filters) underneath. */
function openPlayer() { setView("player"); }
/** Fold the player away back to the page it was opened over, keeping that page's filters. */
function returnFromPlayer() { setView(baseView.value); }
function syncViewFromHash() { view.value = getViewFromHash(); }
function openUserPlaylist(id: string) { clearCollectionFilters(); playlistFilter.value = id; setView("tracks"); }
/** Open a source in the file-manager browser instead of the flat track list. */
function browseSource(id: string) { clearCollectionFilters(); browseSourceId.value = id; setView("source-browser"); }
function openSourceConfig(from: View) { sourceConfigReturn.value = from; setView("source-config"); }

function closeSourceConfig() { setView(sourceConfigReturn.value); }
function openGroup(kind: "artists" | "albums", key: string) { playlistFilter.value = null; artistFilter.value = kind === "artists" ? key : null; albumFilter.value = kind === "albums" ? key : null; sourceFilter.value = null; setView("tracks"); }
function onOpenGroup(key: string) { openGroup(baseView.value === "albums" ? "albums" : "artists", key); }
/** Clicking an artist name on a track opens that artist's collection. */
function openArtist(artist: string) { const key = primaryArtist(artist); if (key) openGroup("artists", key); }
/** Clicking an album name opens that album's collection. */
function openAlbum(album: string) { const key = albumKey(album); if (key) openGroup("albums", key); }
function createPlaylist() { clearCollectionFilters(); editingPlaylist.value = null; setView("playlist-new"); }
function editPlaylist(id: string) { clearCollectionFilters(); editingPlaylist.value = id; setView("playlist-new"); }
function editLyrics(track: Track) { if (!track.path) return; editingLyricsTrack.value = track; closeQueue(); setView("lyrics-edit"); }
function editInfo(track: Track) { if (!track.path) return; editingTrack.value = track; closeQueue(); setView("track-edit"); }
function showTrackInfo(track: Track) { if (!track.path) return; viewingTrack.value = track; closeQueue(); setView("track-info"); }
/** Close an overlay (track info, editors, sponsor) back to the page underneath. */
function closeOverlay() { setView(baseView.value); }
function onPlaylistSaved(id: string) { artistFilter.value = null; albumFilter.value = null; sourceFilter.value = null; playlistFilter.value = id; setView("tracks"); }
function onPlaylistEditorCancel() { navigate("library"); }
function onPlaylistDeleted(id: string) {
  if (playlistFilter.value === id) playlistFilter.value = null;
  setView("playlists");
}
function toggleQueue() {
  if (showQueue.value) closeQueue();
  else openQueue();
}
function openQueue() { showQueue.value = true; }
function closeQueue() { showQueue.value = false; }

/** Background update probe at boot; a failure is intentionally silent. */
async function checkUpdatesOnBoot() {
  try {
    await update.check();
    if (update.shouldPrompt && !profile.firstRun) update.show();
  } catch {
    // A failed background check must never disturb the user.
  }
}

async function bootstrap() {
  await sources.hydrate();
  // Title readings are cheap to read back and make the first title sort instant.
  await loadReadings();
  const firstRun = await profile.hydrate();
  const seeded = await playback.hydrate({ path: profile.profile.lastTrack, position: profile.profile.lastPosition });
  if (seeded) profile.clearLegacyPlayback();
  // Ask Rust for the re-verified edition before revealing the app so the splash
  // shows the right one; never let a slow backend stall boot.
  await Promise.race([license.refresh(), new Promise((resolve) => window.setTimeout(resolve, 1500))]);
  booted.value = true;
  if (firstRun) void loadCachedLibrary();
  void checkUpdatesOnBoot();
  if (!firstRun) {
    // The wizard owns the first fetch; returning users refresh silently.
    void profile.syncRemote();
    if (sources.hasSources) void loadRemoteLibrary({ silent: true });
  }
}

function onWizardFinish() {
  if (sources.hasSources) void loadRemoteLibrary();
  else void loadCachedLibrary();
}

function showError(error: unknown) { pushToast("error", friendlyError(error)); }
async function downloadMetadata(track: Track) {
  downloadingTrackId.value = track.id;
  try {
    await downloadTrackMetadata(track);
    pushToast("success", t("library.menu.metadataDownloaded"));
  } catch (error) {
    pushToast("error", t("library.menu.metadataFailed", { value: friendlyError(error) }));
  } finally { downloadingTrackId.value = null; }
}
function toggleSidebar() { sidebarCollapsed.value = !sidebarCollapsed.value; localStorage.setItem("welkin-sidebar-collapsed", sidebarCollapsed.value ? "1" : "0"); }
/** Re-verify the Pro license from scratch whenever the app regains focus. */
function recheckLicense() { void license.refresh(); if (profile.ready && !profile.firstRun && !profile.conflict) void profile.syncRemote(); }
function onGlobalKeydown(event: KeyboardEvent) {
  if (event.code !== "Space" && event.key !== " ") return;
  const target = event.target as HTMLElement | null;
  if (!target) return;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable) return;
  if (target.closest("button, a, [role='button'], [contenteditable='true']")) return;
  if (!player.currentTrack) return;
  event.preventDefault();
  player.togglePlayback();
}

onMounted(() => { windowBehavior.sync(); window.addEventListener("hashchange", syncViewFromHash); window.addEventListener("keydown", onGlobalKeydown); window.addEventListener("beforeunload", savePlaybackPositionOnLeave); window.addEventListener("pagehide", savePlaybackPositionOnLeave); window.addEventListener("focus", recheckLicense); document.addEventListener("visibilitychange", onVisibilityChange); void initAudio(); initEqualizer(); initEffects(); initLimiter(); void network.start(); void cache.start(); bootDesktopLyrics(); bootMediaControl(); void invoke<string>("ping").catch((error) => console.warn("[welkin] ping failed", describeError(error))); void bootstrap(); });
onUnmounted(() => { savePlaybackPosition(true); stopDesktopLyrics(); stopMediaControl(); window.removeEventListener("hashchange", syncViewFromHash); window.removeEventListener("keydown", onGlobalKeydown); window.removeEventListener("beforeunload", savePlaybackPositionOnLeave); window.removeEventListener("pagehide", savePlaybackPositionOnLeave); window.removeEventListener("focus", recheckLicense); document.removeEventListener("visibilitychange", onVisibilityChange); unlistenPlayback?.(); unlistenPlayback = null; unlistenTransition?.(); unlistenTransition = null; void profile.flush(); });

// Mirror the Rust playback context into the store. The queue / play intent / next
// / previous all live in Rust now; this is the single channel that keeps the UI
// in sync. Listening here (rather than in the store) keeps the store free of any
// Tauri import and means a killed webview simply stops receiving mirrors — the
// Rust side keeps playing and controlling itself.
listen<PlaybackSnapshot>("playback:changed", (event) => {
  player.applySnapshot(event.payload);
}).then((stop) => { unlistenPlayback = stop; }).catch(() => {});
listen<TransitionStatus>("playback:transition", (event) => {
  player.applyTransition(event.payload);
}).then((stop) => { unlistenTransition = stop; }).catch(() => {});
</script>

<template>
  <AmllPlayerView v-if="amllMounted && player.currentTrack" :active="amllActive" :return-view="baseView" @navigate="returnFromPlayer" @closed="amllMounted = false" />
  <AnnualView v-if="showAnnual && view === 'annual'" :loading="loadingLibrary" @back="closeOverlay" @browse="navigate('tracks')" />
  <Transition name="slide">
    <HtmlLyricsView v-if="view === 'player' && player.currentTrack && customLyricsHtml" :html="customLyricsHtml" :return-view="baseView" @navigate="returnFromPlayer" />
    <PlayerView v-else-if="view === 'player' && player.currentTrack && !lyrics.useAmll" :return-view="baseView" @navigate="returnFromPlayer" @queue="toggleQueue" @open-artist="openArtist" @open-album="openAlbum" />
  </Transition>
  <Transition name="info"><TrackInfoView v-if="view === 'track-info' && viewingTrack" :path="viewingTrack.path ?? null" :source-id="viewingTrack.sourceId" @back="closeOverlay" /></Transition>
  <Transition name="info"><LyricsEditorView v-if="view === 'lyrics-edit' && editingLyricsTrack" :path="editingLyricsTrack.path ?? null" :source-id="editingLyricsTrack.sourceId" @back="closeOverlay" @friendly-error="showError" /></Transition>
  <Transition name="info"><TrackEditorView v-if="view === 'track-edit' && editingTrack" :path="editingTrack.path ?? null" :source-id="editingTrack.sourceId" @back="closeOverlay" @friendly-error="showError" /></Transition>
  <Transition name="info"><SponsorView v-if="view === 'sponsor'" @back="closeOverlay" /></Transition>
  <SetupWizard v-if="booted && profile.firstRun" v-model:theme="appearance.mode" @finish="onWizardFinish" />
  <div v-show="view !== 'annual'" class="flex h-screen flex-col overflow-hidden bg-bg text-fg" :class="booted ? '' : 'opacity-0'">
    <AppNavigation placement="header" :active-view="baseView" :active-playlist-id="playlistFilter" :active-artist="artistFilter" :active-album="albumFilter" :active-source="sourceFilter" @navigate="navigate" @create-playlist="createPlaylist" @open-playlist="openUserPlaylist" />
    <div class="relative flex min-h-0 flex-1">
      <AppNavigation placement="sidebar" :active-view="baseView" :collapsed="sidebarCollapsed" :active-playlist-id="playlistFilter" :active-artist="artistFilter" :active-album="albumFilter" :active-source="sourceFilter" @navigate="navigate" @toggle="toggleSidebar" @create-playlist="createPlaylist" @open-playlist="openUserPlaylist" />
      <main class="min-w-0 flex-1 overflow-y-auto">
        <Transition name="page" mode="out-in">
          <LibraryView v-if="baseView === 'library'" key="library" :show-annual="showAnnual" :loading="loadingLibrary" :downloading-track-id="downloadingTrackId" @settings="navigate('settings')" @navigate="navigate" @open-playlist="openUserPlaylist" @download-metadata="downloadMetadata" @edit-lyrics="editLyrics" @edit-info="editInfo" @show-info="showTrackInfo" />
          <TracksView v-else-if="baseView === 'tracks'" key="tracks" @open-artist="openArtist" @open-album="openAlbum" :playlist-id="playlistFilter" :artist="artistFilter" :album="albumFilter" :source-id="sourceFilter" :loading="loadingLibrary" :refreshing="refreshing" :downloading-track-id="downloadingTrackId" @refresh="refreshLibrary" @edit="editPlaylist" @download-metadata="downloadMetadata" @edit-lyrics="editLyrics" @edit-info="editInfo" @show-info="showTrackInfo" />
          <SourcesView v-else-if="baseView === 'sources' || (baseView === 'source-browser' && !browseSourceId)" key="sources" :loading="loadingLibrary" @open="browseSource" @manage="openSourceConfig('sources')" />
          <SourceBrowserView v-else-if="baseView === 'source-browser' && browseSourceId" key="source-browser" :source-id="browseSourceId" :loading="loadingLibrary" :downloading-track-id="downloadingTrackId" @back="navigate('sources')" @download-metadata="downloadMetadata" @edit-lyrics="editLyrics" @edit-info="editInfo" @show-info="showTrackInfo" @open-artist="openArtist" @open-album="openAlbum" />
          <SourceConfigView v-else-if="baseView === 'source-config'" key="source-config" @back="closeSourceConfig" />
          <GroupedLibraryView v-else-if="baseView === 'artists' || baseView === 'albums'" :key="baseView" :kind="baseView === 'artists' ? 'artists' : 'albums'" :loading="loadingLibrary" @open="onOpenGroup" />
          <CategoriesView v-else-if="baseView === 'categories'" key="categories" @navigate="navigate" />
          <FavoritesView v-else-if="baseView === 'favorites'" key="favorites" @open-artist="openArtist" @open-album="openAlbum" :loading="loadingLibrary" :downloading-track-id="downloadingTrackId" @download-metadata="downloadMetadata" @edit-lyrics="editLyrics" @edit-info="editInfo" @show-info="showTrackInfo" />
          <PlaylistsView v-else-if="baseView === 'playlists'" key="playlists" @open-playlist="openUserPlaylist" @edit-playlist="editPlaylist" @create-playlist="createPlaylist" />
          <StatsView v-else-if="baseView === 'stats'" key="stats" :loading="loadingLibrary" :downloading-track-id="downloadingTrackId" @download-metadata="downloadMetadata" @edit-lyrics="editLyrics" @edit-info="editInfo" @show-info="showTrackInfo" />
          <DownloadingView v-else-if="baseView === 'downloading'" key="downloading" />
          <DownloadedView v-else-if="baseView === 'downloaded'" key="downloaded" @open-artist="openArtist" @open-album="openAlbum" />
          <PlaylistEditorView v-else-if="baseView === 'playlist-new'" key="playlist-new" :playlist-id="editingPlaylist" @done="onPlaylistSaved" @deleted="onPlaylistDeleted" @cancel="onPlaylistEditorCancel" />
          <ThemesView v-else-if="baseView === 'themes'" key="themes" @back="closeThemeView" @friendly-error="showError" />
          <SettingsView v-else key="settings" v-model:theme="appearance.mode" @themes="openThemeView('settings')" @sponsor="navigate('sponsor')" @sources="openSourceConfig('settings')" @friendly-error="showError" />
        </Transition>
      </main>
      <Transition name="queue-panel"><div v-if="showQueue" class="absolute inset-y-0 right-0 z-20 w-80 border-l border-line bg-surface"><QueuePanel @close="closeQueue" /></div></Transition>
    </div>
    <PlayerBar v-if="player.currentTrack" @open="openPlayer" @queue="toggleQueue" @open-artist="openArtist" @open-album="openAlbum" />
    <AppNavigation placement="mobile" :active-view="baseView" :active-playlist-id="playlistFilter" :active-artist="artistFilter" :active-album="albumFilter" :active-source="sourceFilter" @navigate="navigate" @create-playlist="createPlaylist" @open-playlist="openUserPlaylist" />
    <ToastStack />
    <AudioQualityModal />
    <SoundSettings @themes="openThemeView()" />
    <MeteredPlaybackModal />
    <UpdateModal @friendly-error="showError" />
    <ProfileConflictDialog v-if="profile.conflict" :conflicts="profile.conflict.conflicts" :saving="profile.saving" @choose="profile.resolveConflict" />
  </div>
</template>
