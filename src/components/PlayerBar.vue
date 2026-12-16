<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import {
  Captions,
  CaptionsOff,
  ChevronUp,
  ListMusic,
  LoaderCircle,
  Pause,
  Play,
  Repeat,
  Repeat1,
  Settings2,
  Shuffle,
  SkipBack,
  SkipForward,
  Sparkles,
  Volume2,
  VolumeX,
} from "@lucide/vue";
import { usePlayerStore } from "../stores/player";
import { useDesktopLyricsStore } from "../stores/desktopLyrics";
import { requestDesktopLyricPermission } from "../composables/useDesktopLyrics";
import { coverPending, initial, percent } from "../lib/format";
import { seekPercent } from "../lib/audio";
import * as audioQuality from "../lib/audioQuality";
import * as equalizer from "../lib/equalizer";
import LayeredSelect from "./LayeredSelect.vue";
import RealtimeWaveform from "./RealtimeWaveform.vue";
import TransitionInline from "./TransitionInline.vue";
import TransitionCues from "./TransitionCues.vue";
import { useTransitionIndicator } from "../composables/useTransitionIndicator";

defineProps<{ waveform?: boolean }>();
const emit = defineEmits<{ open: []; queue: []; openArtist: [artist: string]; openAlbum: [album: string] }>();

const { t } = useI18n();
const player = usePlayerStore();
const desktopLyrics = useDesktopLyricsStore();
const { active: transitionActive } = useTransitionIndicator();
/** Mobile control tray; desktop always renders the full set of controls. */
const expanded = ref(false);

/**
 * Scrub state. While the user drags, the slider shows `seekValue` instead of
 * `player.progress`, so the engine's ~4 Hz state ticks cannot yank the thumb
 * back mid-gesture. The value is committed on pointer release (and on `change`
 * for keyboard), never left dangling as a bare preview.
 */
const seekValue = ref<number | null>(null);
const sliderValue = computed(() => seekValue.value ?? player.progress);
let pointerSeeking = false;
let pointerCommitDone = false;

const repeatTitle = computed(() => player.repeat === "one" ? t("controls.repeatOne") : player.repeat === "all" ? t("controls.repeatAll") : t("controls.repeatOff"));
const shuffleTitle = computed(() =>
  player.orderLocked ? t("controls.shuffleLocked") : player.shuffle ? t("controls.shuffleOn") : t("controls.shuffleOff"),
);
const desktopLyricsTitle = computed(() => desktopLyrics.settings.enabled ? t("settings.desktopLyrics.close") : t("settings.desktopLyrics.open"));

/** Playback-speed picker. The store owns the value; this maps it to strings. */
const speedOptions = ["0.5", "0.75", "1", "1.25", "1.5", "1.75", "2"].map((value) => ({ value, label: `${value}×` }));
const speed = computed({
  get: () => String(player.playbackRate),
  set: (value: string) => player.setPlaybackRate(Number(value)),
});

/**
 * The quality button always shows just the rate in use right now. Clicking it
 * opens the picker modal.
 */
const rateText = computed(() => {
  const currentRate = player.outputRate || player.workRate || player.sampleRate || 0;
  return currentRate > 48000 ? "Hi-Res" : audioQuality.formatRate(currentRate);
});
const rateTitle = computed(() => `${t("audioQuality.title")}: ${rateText.value}`);
function openQuality() {
  void audioQuality.refreshDeviceInfo();
  audioQuality.qualityModalOpen.value = true;
}

/** Open the sound-settings floating window next to the quality picker. */
function openSoundSettings() {
  equalizer.eqWindowOpen.value = true;
}

/** Toggle the floating lyrics; on Android ask for the overlay grant first. */
function toggleDesktopLyrics() {
  if (!desktopLyrics.supported) return;
  if (desktopLyrics.platform === "android" && !desktopLyrics.permissionGranted && !desktopLyrics.settings.enabled) {
    void requestDesktopLyricPermission();
    return;
  }
  desktopLyrics.update({ enabled: !desktopLyrics.settings.enabled });
}

function onSeek(event: Event) {
  const value = Number((event.target as HTMLInputElement).value);
  if (!Number.isFinite(value)) return;
  seekValue.value = value;
  pointerCommitDone = false;
  seekPercent(value, false);
}

function commitSeek(event: Event) {
  // `change` handles keyboard and is the normal release path, but the webview
  // can skip it after a pointer release; a pointer gesture already commits.
  if (pointerSeeking) return;
  if (pointerCommitDone) {
    pointerCommitDone = false;
    return;
  }
  const value = Number((event.target as HTMLInputElement).value);
  if (!Number.isFinite(value)) return;
  seekValue.value = null;
  seekPercent(value, true);
}

function beginSeek() {
  pointerSeeking = true;
  pointerCommitDone = false;
  seekValue.value = player.progress;
}

function endSeek() {
  if (!pointerSeeking) return;
  pointerSeeking = false;
  if (pointerCommitDone) return;
  const value = seekValue.value;
  if (value === null) return;
  pointerCommitDone = true;
  seekValue.value = null;
  seekPercent(value, true);
}
</script>

<template>
  <footer class="relative border-t border-line bg-surface">
    <TransitionCues class="top-[1.5px]" />
    <input
      :value="sliderValue"
      :style="{ '--fill': percent(sliderValue), '--buffered': percent(player.bufferedProgress) }"
      class="ak-slider absolute inset-x-0 top-0 z-10"
      type="range"
      min="0"
      max="100"
      aria-label="Playback position"
      @pointerdown="beginSeek"
      @input="onSeek"
      @change="commitSeek"
      @pointerup="endSeek"
      @pointercancel="endSeek"
      @lostpointercapture="endSeek"
    />
    <div v-if="waveform" class="player-waveform pointer-events-none absolute bottom-full left-1/2 z-20 w-full -translate-x-1/2 md:w-[70%]">
      <RealtimeWaveform fit class="text-accent" />
    </div>
    <div class="flex h-[72px] items-center gap-4 px-4">
      <div class="grid min-w-0 flex-1 grid-cols-[44px_minmax(0,1fr)] items-center gap-x-3 gap-y-0.5 md:w-[220px] md:flex-none">
        <button
          type="button"
          class="row-span-2 grid h-11 w-11 place-items-center overflow-hidden text-lg font-black text-media/90"
          :style="{ backgroundColor: player.currentTrack?.color }"
          @click="emit('open')"
        >
          <img
            v-if="player.currentTrack?.cover"
            :key="player.currentTrack.cover"
            :src="player.currentTrack.cover"
            alt=""
            decoding="async"
            class="bar-art-in h-full w-full object-cover"
          />
          <LoaderCircle v-else-if="player.currentTrack && coverPending(player.currentTrack)" :size="18" :stroke-width="2" class="animate-spin" />
          <template v-else>{{ player.currentTrack ? initial(player.currentTrack) : "" }}</template>
        </button>
        <button type="button" class="min-w-0 truncate text-left text-[13px] font-semibold tracking-wide transition-colors hover:text-accent" @click="emit('open')">{{ player.currentTrack?.title }}</button>
        <div class="flex min-w-0 items-center gap-1 text-[13px] text-dim">
          <button v-if="player.currentTrack?.artist" type="button" class="min-w-0 max-w-[50%] shrink-0 truncate text-left text-muted transition-colors hover:text-accent" :title="t('library.openArtist')" @click.stop="emit('openArtist', player.currentTrack?.artist ?? '')">{{ player.currentTrack.artist }}</button>
          <TransitionInline v-if="transitionActive" class="min-w-0 flex-1 text-[12px]" />
          <template v-else>
            <span v-if="player.currentTrack?.artist && player.currentTrack?.album" class="shrink-0 text-dim">·</span>
            <button v-if="player.currentTrack?.album" type="button" class="min-w-0 truncate text-left text-dim transition-colors hover:text-accent" :title="t('library.openAlbum')" @click.stop="emit('openAlbum', player.currentTrack?.album ?? '')">{{ player.currentTrack.album }}</button>
          </template>
        </div>
      </div>

      <div class="absolute left-1/2 hidden -translate-x-1/2 items-center gap-2 md:flex">
        <button class="grid h-9 w-9 place-items-center" :class="player.orderLocked ? 'text-accent' : player.shuffle ? 'text-accent' : 'text-muted'" :title="shuffleTitle" :disabled="player.orderLocked" @click="player.toggleShuffle()">
          <Sparkles v-if="player.orderLocked" :size="16" :stroke-width="1.8" />
          <Shuffle v-else :size="16" :stroke-width="1.8" />
        </button>
        <button class="grid h-10 w-10 place-items-center text-fg transition-colors hover:text-accent" @click="player.previous()">
          <SkipBack :size="18" :stroke-width="2" />
        </button>
        <button
          class="ak-clip grid h-11 w-11 place-items-center bg-accent text-accent-fg transition-transform hover:scale-[1.03] active:scale-95"
          :aria-label="player.isPlaying ? t('controls.pause') : t('controls.play')"
          @click="player.togglePlayback()"
        >
          <Pause v-if="player.isPlaying" :size="20" :stroke-width="2.2" />
          <Play v-else :size="20" :stroke-width="2.2" />
        </button>
        <button class="grid h-10 w-10 place-items-center text-fg transition-colors hover:text-accent" @click="player.next()">
          <SkipForward :size="18" :stroke-width="2" />
        </button>
        <button class="grid h-9 w-9 place-items-center" :class="player.repeat !== 'off' ? 'text-accent' : 'text-muted'" :title="repeatTitle" @click="player.cycleRepeat()">
          <Repeat1 v-if="player.repeat === 'one'" :size="16" :stroke-width="1.8" />
          <Repeat v-else :size="16" :stroke-width="1.8" />
        </button>
      </div>

      <div class="ml-auto flex items-center gap-2">
        <span class="hidden font-mono text-[13px] tabular-nums text-muted lg:block">
          {{ player.elapsedTime }} / {{ player.totalTime }}
        </span>
        <button
          type="button"
          class="hidden transition-colors md:block"
          :class="desktopLyrics.settings.enabled ? 'text-accent' : 'text-muted hover:text-fg'"
          :title="desktopLyricsTitle"
          :aria-label="desktopLyricsTitle"
          :aria-pressed="desktopLyrics.settings.enabled"
          :disabled="!desktopLyrics.supported"
          @click="toggleDesktopLyrics"
        >
          <Captions v-if="desktopLyrics.settings.enabled" :size="17" :stroke-width="1.8" />
          <CaptionsOff v-else :size="17" :stroke-width="1.8" />
        </button>
        <button
          class="hidden text-muted transition-colors hover:text-fg sm:block"
          :title="t('controls.queue')"
          :aria-label="t('controls.queue')"
          @click="emit('queue')"
        >
          <ListMusic :size="17" :stroke-width="1.8" />
        </button>
        <LayeredSelect
          v-model="speed"
          :options="speedOptions"
          :label="t('controls.speed')"
          variant="text"
          class="hidden md:block"
        />
        <button
          type="button"
          class="hidden transition-colors md:block"
          :title="t('soundSettings.title')"
          :aria-label="t('soundSettings.title')"
          :class="equalizer.eqEnabled.value ? 'text-accent' : 'text-muted hover:text-fg'"
          @click="openSoundSettings"
        >
          <Settings2 :size="17" :stroke-width="1.8" />
        </button>
        <button
          type="button"
          class="hidden font-mono text-[11px] tabular-nums text-dim transition-colors hover:text-accent md:block"
          :title="rateTitle"
          :aria-label="t('audioQuality.title')"
          @click="openQuality"
        >
          {{ rateText }}
        </button>
        <div class="hidden items-center gap-2 md:flex">
          <button
            type="button"
            class="text-dim transition-colors hover:text-fg"
            :title="player.muted ? t('controls.unmute') : t('controls.mute')"
            :aria-label="player.muted ? t('controls.unmute') : t('controls.mute')"
            @click="player.toggleMute()"
          >
            <VolumeX v-if="player.muted" :size="17" :stroke-width="1.8" />
            <Volume2 v-else :size="17" :stroke-width="1.8" />
          </button>
          <input
            v-model.number="player.volume"
            :style="{ '--fill': percent(player.volume) }"
            class="ak-slider w-24"
            type="range"
            min="0"
            max="100"
            aria-label="Volume"
          />
        </div>
        <button
          class="grid h-10 w-10 place-items-center bg-accent text-accent-fg transition-transform hover:scale-[1.03] active:scale-95 md:hidden"
          :aria-label="player.isPlaying ? t('controls.pause') : t('controls.play')"
          @click="player.togglePlayback()"
        >
          <Pause v-if="player.isPlaying" :size="18" :stroke-width="2.2" />
          <Play v-else :size="18" :stroke-width="2.2" />
        </button>
        <button
          type="button"
          class="grid h-10 w-10 place-items-center text-muted transition-colors hover:text-fg md:hidden"
          :title="t(expanded ? 'controls.collapse' : 'controls.expand')"
          :aria-label="t(expanded ? 'controls.collapse' : 'controls.expand')"
          :aria-expanded="expanded"
          @click="expanded = !expanded"
        >
          <ChevronUp :size="18" :stroke-width="2" class="transition-transform duration-300" :class="expanded ? 'rotate-180' : ''" />
        </button>
      </div>
    </div>

    <Transition name="tray">
      <div v-if="expanded" class="player-tray md:hidden">
      <div class="overflow-hidden">
      <div class="grid gap-3 border-t border-line px-4 py-3">
      <div class="flex items-center justify-between">
        <button class="grid h-10 w-10 place-items-center" :class="player.orderLocked ? 'text-accent' : player.shuffle ? 'text-accent' : 'text-muted'" :title="shuffleTitle" :aria-label="shuffleTitle" :disabled="player.orderLocked" @click="player.toggleShuffle()">
          <Sparkles v-if="player.orderLocked" :size="17" :stroke-width="1.8" />
          <Shuffle v-else :size="17" :stroke-width="1.8" />
        </button>
        <button class="grid h-10 w-10 place-items-center text-fg transition-colors hover:text-accent" :title="t('controls.previous')" :aria-label="t('controls.previous')" @click="player.previous()">
          <SkipBack :size="20" :stroke-width="2" />
        </button>
        <button class="grid h-10 w-10 place-items-center text-fg transition-colors hover:text-accent" :title="t('controls.next')" :aria-label="t('controls.next')" @click="player.next()">
          <SkipForward :size="20" :stroke-width="2" />
        </button>
        <button class="grid h-10 w-10 place-items-center" :class="player.repeat !== 'off' ? 'text-accent' : 'text-muted'" :title="repeatTitle" :aria-label="repeatTitle" @click="player.cycleRepeat()">
          <Repeat1 v-if="player.repeat === 'one'" :size="17" :stroke-width="1.8" />
          <Repeat v-else :size="17" :stroke-width="1.8" />
        </button>
        <button class="grid h-10 w-10 place-items-center transition-colors" :class="desktopLyrics.settings.enabled ? 'text-accent' : 'text-muted hover:text-fg'" :title="desktopLyricsTitle" :aria-label="desktopLyricsTitle" :aria-pressed="desktopLyrics.settings.enabled" :disabled="!desktopLyrics.supported" @click="toggleDesktopLyrics">
          <Captions v-if="desktopLyrics.settings.enabled" :size="18" :stroke-width="1.8" />
          <CaptionsOff v-else :size="18" :stroke-width="1.8" />
        </button>
        <button class="grid h-10 w-10 place-items-center text-muted transition-colors hover:text-fg" :title="t('controls.queue')" :aria-label="t('controls.queue')" @click="emit('queue')">
          <ListMusic :size="18" :stroke-width="1.8" />
        </button>
      </div>
      <div class="flex flex-wrap items-center gap-3">
        <span class="font-mono text-[12px] tabular-nums text-muted">{{ player.elapsedTime }} / {{ player.totalTime }}</span>
        <div class="ml-auto flex items-center gap-2">
          <LayeredSelect
            v-model="speed"
            :options="speedOptions"
            :label="t('controls.speed')"
            variant="text"
            class="shrink-0"
          />
          <button
            type="button"
            class="shrink-0 font-mono text-[12px] tabular-nums text-muted transition-colors hover:text-accent"
            :title="rateTitle"
            :aria-label="t('audioQuality.title')"
            @click="openQuality"
          >
            {{ rateText }}
          </button>
          <button
            type="button"
            class="grid h-8 w-8 shrink-0 place-items-center transition-colors"
            :class="equalizer.eqEnabled.value ? 'text-accent' : 'text-muted hover:text-fg'"
            :title="t('soundSettings.title')"
            :aria-label="t('soundSettings.title')"
            @click="openSoundSettings"
          >
            <Settings2 :size="16" :stroke-width="1.8" />
          </button>
          <button type="button" class="text-dim transition-colors hover:text-fg" :title="player.muted ? t('controls.unmute') : t('controls.mute')" :aria-label="player.muted ? t('controls.unmute') : t('controls.mute')" @click="player.toggleMute()">
            <VolumeX v-if="player.muted" :size="17" :stroke-width="1.8" />
            <Volume2 v-else :size="17" :stroke-width="1.8" />
          </button>
          <input v-model.number="player.volume" :style="{ '--fill': percent(player.volume) }" class="ak-slider w-16 min-w-0 sm:w-28" type="range" min="0" max="100" aria-label="Volume" />
        </div>
      </div>
      </div>
      </div>
      </div>
    </Transition>
  </footer>
</template>

<style scoped>
.player-tray {
  display: grid;
  grid-template-rows: 1fr;
}

.player-tray > * {
  min-height: 0;
  overflow: hidden;
}

.tray-enter-active,
.tray-leave-active {
  transition: grid-template-rows 300ms cubic-bezier(0.2, 0.8, 0.2, 1), opacity 220ms ease;
}

.tray-enter-from,
.tray-leave-to {
  grid-template-rows: 0fr;
  opacity: 0;
}

/* Keep the mini-bar artwork quiet: a plain fade-in on each track change. */
.bar-art-in {
  animation: bar-art-in 260ms ease both;
}

@keyframes bar-art-in {
  from {
    opacity: 0;
  }
  to {
    opacity: 1;
  }
}

@media (prefers-reduced-motion: reduce) {
  .bar-art-in {
    animation: none;
  }
}
</style>
