<!--
 Copyright 2026 Atemukesu
 SPDX-License-Identifier: GPL-3.0-only
-->

<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowLeft, Check, Download, ExternalLink, FolderOpen, Moon, Package, Palette, RefreshCw, ShieldAlert, Sun, Trash2, User } from "@lucide/vue";
import { themeTokensForMode } from "../lib/theme";
import type { ThemeManifest } from "../lib/theme";
import { readThemePackFile } from "../lib/themePack";
import { invoke } from "../api";
import { isTauri } from "../lib/desktopLyric";
import { developerMode } from "../lib/developerMode";
import { refreshThemeDevPacks, startThemeDev, stopThemeDev, themeDev, themeDevAvailable } from "../lib/themeDev";
import { pushToast } from "../lib/toast";
import { useThemeStore } from "../stores/theme";

const emit = defineEmits<{ back: []; friendlyError: [error: unknown] }>();
const { t } = useI18n();
const theme = useThemeStore();

const fileInput = ref<HTMLInputElement | null>(null);
const reading = ref(false);
const installError = ref("");
/** Manifest waiting for the user to acknowledge the security warning. */
const pending = ref<ThemeManifest | null>(null);
const confirmRemoveId = ref<string | null>(null);

/** Dev-only hot-reload controls. */
const devSelectedKey = ref("");
/** Directory currently being scanned; defaults to the repo's example packs. */
const devDir = ref("example/themes");
const devBusy = ref(false);
const devListError = ref("");

const devStatusLabel = computed(() => {
  if (!themeDev.key) return t("themes.dev.idle");
  if (themeDev.status === "loading") return t("themes.dev.loading");
  if (themeDev.status === "error") return t("themes.dev.failed", { value: themeDev.error });
  if (themeDev.updatedAt) {
    return t("themes.dev.watching", {
      time: new Date(themeDev.updatedAt).toLocaleTimeString(),
    });
  }
  return t("themes.dev.watchingNoUpdate");
});

const pendingIsReplacement = computed(() => !!pending.value && theme.packs.some((pack) => pack.id === pending.value?.id));

function tokensFor(manifest: ThemeManifest) {
  return themeTokensForMode(manifest, theme.mode) ?? {};
}

function pickInstall() {
  installError.value = "";
  fileInput.value?.click();
}

async function onFileSelected(event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;

  reading.value = true;
  installError.value = "";
  try {
    pending.value = await readThemePackFile(file);
  } catch (error) {
    installError.value = t("themes.invalid", { value: error instanceof Error ? error.message : String(error) });
    emit("friendlyError", error);
  } finally {
    reading.value = false;
  }
}

function confirmInstall() {
  if (!pending.value) return;
  const manifest = pending.value;
  theme.installPack(manifest, true);
  pending.value = null;
  pushToast("success", t("themes.installDone", { name: manifest.name }));
}

function activate(id: string) {
  theme.activatePack(id);
}

function remove(pack: ThemeManifest) {
  theme.uninstallPack(pack.id);
  confirmRemoveId.value = null;
  pushToast("success", t("themes.removeDone", { name: pack.name }));
}

function modeLabel(manifest: ThemeManifest): string {
  if (manifest.variants.light && manifest.variants.dark) return t("themes.bothModes");
  return manifest.variants.dark ? t("themes.darkOnly") : t("themes.lightOnly");
}

/** Packs may pin a single mode; disable the unsupported toggle. */
function modeSupported(next: "light" | "dark") {
  const pack = theme.appliedPack;
  return !pack || !!pack.variants[next];
}

function accentTitle(item: { key?: string; name?: string }) {
  return item.key ? t(item.key) : (item.name ?? "");
}

/** Preview colour for a pack card: its selected/default accent, or current accent. */
function packAccentSwatch(pack: ThemeManifest): string {
  return theme.accentForPack(pack.id)?.swatch ?? "var(--accent)";
}

/** Re-scan the selected directory and return the packs currently on disk. */
async function refreshDevList(target = devDir.value) {
  if (!themeDevAvailable) return;
  const dir = target.trim();
  if (!dir) {
    devListError.value = t("themes.dev.dirPlaceholder");
    return;
  }
  devBusy.value = true;
  devListError.value = "";
  try {
    const packs = await refreshThemeDevPacks(dir);
    devDir.value = themeDev.root || dir;
    if (themeDev.key && packs.some((pack) => pack.key === themeDev.key)) {
      devSelectedKey.value = themeDev.key;
    } else if (!packs.some((pack) => pack.key === devSelectedKey.value)) {
      devSelectedKey.value = packs[0]?.key ?? "";
    }
  } catch (error) {
    devListError.value = error instanceof Error ? error.message : String(error);
  } finally {
    devBusy.value = false;
  }
}

/** Native folder picker; browsers fall back to typing the path by hand. */
async function chooseDevDir() {
  if (!themeDevAvailable) return;
  devListError.value = "";
  if (!isTauri()) {
    devListError.value = t("themes.dev.pickUnavailable");
    return;
  }
  try {
    const folder = await invoke<string | null>("pick_local_folder");
    if (!folder) return;
    devDir.value = folder;
    await refreshDevList(folder);
  } catch (error) {
    devListError.value = error instanceof Error ? error.message : String(error);
  }
}

async function toggleDevWatch() {
  if (!themeDevAvailable) return;
  devBusy.value = true;
  devListError.value = "";
  try {
    if (themeDev.key) {
      stopThemeDev();
      return;
    }
    const dir = devDir.value.trim();
    if (!dir) {
      devListError.value = t("themes.dev.dirPlaceholder");
      return;
    }
    const packs = await refreshThemeDevPacks(dir);
    devDir.value = themeDev.root;
    const key = packs.some((pack) => pack.key === devSelectedKey.value)
      ? devSelectedKey.value
      : packs[0]?.key;
    if (!key) {
      devListError.value = t("themes.dev.empty");
      return;
    }
    devSelectedKey.value = key;
    await startThemeDev(themeDev.root, key);
  } catch (error) {
    devListError.value = error instanceof Error ? error.message : String(error);
  } finally {
    devBusy.value = false;
  }
}

onMounted(() => {
  if (!themeDevAvailable || !developerMode.value) return;
  devDir.value = themeDev.root || devDir.value;
  if (themeDev.key) devSelectedKey.value = themeDev.key;
  void refreshDevList(themeDev.root || devDir.value);
});
</script>

<template>
  <div class="mx-auto w-full max-w-4xl p-6 lg:p-8">
    <header class="pb-4">
      <button type="button" class="flex items-center gap-2 text-[11px] font-semibold uppercase tracking-[0.25em] text-dim transition-colors hover:text-fg" @click="emit('back')">
        <ArrowLeft :size="14" />
        {{ t("themes.back") }}
      </button>
      <p class="mt-5 flex items-center gap-2 text-[13px] font-semibold uppercase tracking-[0.35em] text-accent"><span class="h-2 w-2 bg-accent"></span>{{ t("themes.eyebrow") }}</p>
      <h1 class="mt-4 text-4xl font-black uppercase leading-none tracking-tight sm:text-5xl">{{ t("themes.title") }}</h1>
      <p class="mt-3 max-w-2xl text-sm leading-[1.7] text-muted">{{ t("themes.subtitle") }}</p>
    </header>

    <section class="ak-frame mt-4 grid gap-6 border border-line bg-surface p-6 lg:grid-cols-[1fr_1.3fr]">
      <div>
        <h2 class="text-sm font-bold uppercase tracking-[0.2em]">{{ t("themes.appearance") }}</h2>
        <p class="mt-2 text-sm text-muted">{{ t("themes.appearanceDesc") }}</p>
      </div>
      <div class="grid gap-5">
        <div class="flex items-center justify-between gap-4">
          <span class="text-[13px] font-semibold uppercase tracking-[0.2em] text-dim">{{ t("theme.label") }}</span>
          <div class="ak-segment inline-flex border border-line">
            <button type="button" :disabled="!modeSupported('light')" :title="modeSupported('light') ? undefined : t('themes.modeUnavailable')" class="flex h-9 items-center gap-2 px-3 text-[13px] font-semibold uppercase tracking-[0.2em] disabled:cursor-not-allowed disabled:opacity-40" :class="theme.mode === 'light' ? 'bg-accent text-accent-fg' : 'text-muted hover:text-fg'" @click="theme.mode = 'light'"><Sun :size="14" />{{ t("theme.light") }}</button>
            <button type="button" :disabled="!modeSupported('dark')" :title="modeSupported('dark') ? undefined : t('themes.modeUnavailable')" class="flex h-9 items-center gap-2 border-l border-line px-3 text-[13px] font-semibold uppercase tracking-[0.2em] disabled:cursor-not-allowed disabled:opacity-40" :class="theme.mode === 'dark' ? 'bg-accent text-accent-fg' : 'text-muted hover:text-fg'" @click="theme.mode = 'dark'"><Moon :size="14" />{{ t("theme.dark") }}</button>
          </div>
        </div>
        <div class="grid gap-1.5">
          <div class="flex items-center justify-between gap-4">
            <span class="text-[13px] font-semibold uppercase tracking-[0.2em] text-dim">{{ theme.selectedPackAccent ? t("themes.variantLabel") : t("accent.label") }}</span>
            <div class="flex flex-wrap items-center justify-end gap-2">
              <button v-for="item in theme.accentOptions" :key="item.id" type="button" class="ak-swatch h-5 w-5 border-2 transition-transform hover:scale-110" :style="{ backgroundColor: item.swatch, borderColor: theme.activeAccentId === item.id ? 'var(--fg)' : 'transparent' }" :title="accentTitle(item)" @click="theme.setAccent(item.id)"></button>
            </div>
          </div>
          <p v-if="theme.selectedPackAccent" class="text-right text-[11px] leading-relaxed text-dim">{{ t("themes.packAccentsHint", { name: theme.appliedPack?.name ?? "" }) }}</p>
        </div>
      </div>
    </section>

    <section v-if="themeDevAvailable && developerMode" class="ak-frame mt-8 border border-dashed border-line bg-surface p-6">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="min-w-0">
          <h2 class="flex items-center gap-2 text-sm font-bold uppercase tracking-[0.2em]">
            <RefreshCw :size="14" class="text-accent" />{{ t("themes.dev.title") }}
          </h2>
          <p class="mt-2 max-w-2xl text-sm leading-[1.7] text-muted">{{ t("themes.dev.desc") }}</p>
        </div>
        <span class="shrink-0 border border-warning/50 px-2 py-1 text-[10px] font-bold uppercase tracking-[0.14em] text-warning">{{ t("themes.dev.badge") }}</span>
      </div>

      <div class="mt-4 grid gap-2">
        <span class="text-[13px] font-semibold uppercase tracking-[0.2em] text-dim">{{ t("themes.dev.dirLabel") }}</span>
        <div class="flex flex-wrap items-center gap-2">
          <input v-model="devDir" :disabled="devBusy || !!themeDev.key" :placeholder="t('themes.dev.dirPlaceholder')" class="h-10 min-w-0 flex-1 border border-line bg-elevated px-3 font-mono text-[12px] text-fg outline-none focus:border-accent disabled:opacity-60" @keydown.enter.prevent="refreshDevList()" />
          <button type="button" class="flex h-10 items-center gap-2 border border-line px-3 text-[12px] font-semibold uppercase tracking-[0.14em] text-muted transition-colors hover:text-fg disabled:opacity-50" :disabled="devBusy || !!themeDev.key" @click="chooseDevDir">
            <FolderOpen :size="14" />{{ t("themes.dev.chooseDir") }}
          </button>
          <button type="button" class="flex h-10 items-center gap-2 border border-line px-3 text-[12px] font-semibold uppercase tracking-[0.14em] text-muted transition-colors hover:text-fg disabled:opacity-50" :disabled="devBusy" @click="refreshDevList()">
            <RefreshCw :size="14" />{{ t("themes.dev.loadDir") }}
          </button>
        </div>
      </div>

      <div class="mt-3 flex flex-wrap items-center gap-2">
        <select v-model="devSelectedKey" :disabled="devBusy || !!themeDev.key" class="h-10 min-w-0 flex-1 border border-line bg-elevated px-3 text-[13px] text-fg outline-none focus:border-accent disabled:opacity-60">
          <option v-if="themeDev.packs.length === 0" value="">{{ t("themes.dev.empty") }}</option>
          <option v-for="pack in themeDev.packs" :key="pack.key" :value="pack.key">{{ pack.name }} · {{ pack.dir }}</option>
        </select>
        <button type="button" class="ak-clip-tr h-10 bg-accent px-4 text-[12px] font-bold uppercase tracking-[0.16em] text-accent-fg disabled:opacity-60" :disabled="devBusy || (!devSelectedKey && !themeDev.key)" @click="toggleDevWatch">
          {{ themeDev.key ? t("themes.dev.stop") : t("themes.dev.start") }}
        </button>
      </div>

      <p v-if="devListError" class="mt-3 border-l-2 border-danger pl-3 text-xs leading-relaxed text-danger">{{ devListError }}</p>
      <p class="mt-3 flex items-center gap-2 text-[11px] font-semibold uppercase tracking-[0.12em]" :class="themeDev.status === 'error' ? 'text-danger' : themeDev.key ? 'text-accent' : 'text-dim'">
        <span class="h-1.5 w-1.5 bg-current"></span>{{ devStatusLabel }}
      </p>
      <p class="mt-2 text-[11px] leading-relaxed text-dim">{{ t("themes.dev.hint") }}</p>
    </section>

    <section class="mt-8">
      <div class="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h2 class="text-sm font-bold uppercase tracking-[0.2em]">{{ t("themes.installed") }}</h2>
          <p class="mt-2 text-sm text-muted">{{ t("themes.installedDesc", { count: theme.packs.length }) }}</p>
        </div>
        <button type="button" class="ak-clip-tr flex h-10 items-center gap-2 bg-accent px-5 text-[13px] font-bold uppercase tracking-[0.25em] text-accent-fg disabled:opacity-60" :disabled="reading" @click="pickInstall">
          <Download :size="15" />
          {{ reading ? t("themes.reading") : t("themes.install") }}
        </button>
        <input ref="fileInput" type="file" accept=".json,.zip,application/json,application/zip" class="hidden" @change="onFileSelected" />
      </div>

      <p v-if="installError" class="mt-3 border-l-2 border-danger pl-3 text-xs leading-relaxed text-danger">{{ installError }}</p>

      <div class="mt-4 grid gap-4 sm:grid-cols-2">
        <article class="ak-frame flex flex-col border border-line bg-surface p-4" :class="theme.isDefaultActive ? 'border-accent' : ''">
          <div class="flex items-start justify-between gap-3">
            <div class="min-w-0">
              <p class="flex items-center gap-2 text-[12px] font-bold uppercase tracking-[0.16em]"><Package :size="14" class="text-accent" />{{ t("themes.builtin") }}</p>
              <h3 class="mt-2 text-lg font-black tracking-tight">{{ t("themes.builtinName") }}</h3>
            </div>
            <span v-if="theme.isDefaultActive" class="flex shrink-0 items-center gap-1 bg-accent px-2 py-1 text-[10px] font-bold uppercase tracking-[0.12em] text-accent-fg"><Check :size="12" />{{ t("themes.active") }}</span>
          </div>
          <p class="mt-3 text-xs leading-relaxed text-muted">{{ t("themes.builtinDesc") }}</p>
          <div class="mt-auto flex items-center justify-between gap-3 pt-5">
            <div class="flex items-center gap-1.5">
              <span class="h-5 w-5 border border-line bg-bg"></span>
              <span class="h-5 w-5 border border-line bg-surface"></span>
              <span class="h-5 w-5 border border-line bg-fg"></span>
              <span class="h-5 w-5 border border-line bg-accent"></span>
            </div>
            <button v-if="!theme.isDefaultActive" type="button" class="ak-clip-tr h-9 bg-accent px-4 text-[12px] font-bold uppercase tracking-[0.18em] text-accent-fg" @click="theme.useDefaultTheme()">{{ t("themes.apply") }}</button>
          </div>
        </article>

        <article v-for="pack in theme.packs" :key="pack.id" class="ak-frame flex flex-col border border-line bg-surface p-4" :class="theme.activeId === pack.id ? 'border-accent' : ''">
          <div class="flex items-start justify-between gap-3">
            <div class="min-w-0">
              <p class="flex items-center gap-2 text-[12px] font-bold uppercase tracking-[0.16em]"><Palette :size="14" class="text-accent" />{{ t("themes.pack") }}</p>
              <h3 class="mt-2 truncate text-lg font-black tracking-tight">{{ pack.name }}</h3>
              <p class="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-dim">
                <span class="inline-flex items-center gap-1"><User :size="11" />{{ pack.author || t("themes.unknownAuthor") }}</span>
                <span v-if="pack.version">v{{ pack.version }}</span>
                <span class="border border-line px-1.5 py-0.5">{{ modeLabel(pack) }}</span>
                <span v-if="pack.category" class="border border-line px-1.5 py-0.5">{{ pack.category }}</span>
              </p>
            </div>
            <span v-if="theme.activeId === pack.id" class="flex shrink-0 items-center gap-1 bg-accent px-2 py-1 text-[10px] font-bold uppercase tracking-[0.12em] text-accent-fg"><Check :size="12" />{{ t("themes.active") }}</span>
          </div>

          <p v-if="pack.description" class="mt-3 line-clamp-2 text-xs leading-relaxed text-muted">{{ pack.description }}</p>

          <div class="mt-4 flex items-center gap-1.5">
            <span class="h-7 flex-1 border" :style="{ backgroundColor: tokensFor(pack).bg || 'var(--bg)', borderColor: tokensFor(pack).line || 'var(--line)' }"></span>
            <span class="h-7 flex-1 border" :style="{ backgroundColor: tokensFor(pack).surface || 'var(--surface)', borderColor: tokensFor(pack).line || 'var(--line)' }"></span>
            <span class="h-7 flex-1 border" :style="{ backgroundColor: tokensFor(pack).elevated || 'var(--elevated)', borderColor: tokensFor(pack).line || 'var(--line)' }"></span>
            <span class="h-7 flex-1 border" :style="{ backgroundColor: tokensFor(pack).fg || 'var(--fg)', borderColor: tokensFor(pack).line || 'var(--line)' }"></span>
            <span class="h-7 flex-1 border" :style="{ backgroundColor: packAccentSwatch(pack), borderColor: tokensFor(pack).line || 'var(--line)' }"></span>
          </div>

          <p v-if="pack.css || pack.lyricsHtml" class="mt-3 flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-[0.12em] text-warning">
            <ShieldAlert :size="12" />
            {{ pack.css && pack.lyricsHtml ? t("themes.containsCssAndLyrics") : pack.css ? t("themes.containsCss") : t("themes.containsLyrics") }}
          </p>
          <p v-else class="mt-3 text-[11px] uppercase tracking-[0.12em] text-dim">{{ t("themes.noCss") }}</p>

          <div class="mt-auto flex items-center justify-between gap-2 pt-4">
            <a v-if="pack.homepage" class="flex min-w-0 items-center gap-1 text-[11px] text-dim transition-colors hover:text-fg" :href="pack.homepage" target="_blank" rel="noreferrer noopener" @click.prevent="openUrl(pack.homepage!)"><ExternalLink :size="12" class="shrink-0" /><span class="truncate">{{ t("themes.homepage") }}</span></a>
            <span v-else></span>
            <div class="flex shrink-0 items-center gap-2">
              <button v-if="theme.activeId !== pack.id" type="button" class="ak-clip-tr h-9 bg-accent px-4 text-[12px] font-bold uppercase tracking-[0.18em] text-accent-fg" @click="activate(pack.id)">{{ t("themes.apply") }}</button>
              <template v-if="confirmRemoveId === pack.id">
                <button type="button" class="h-9 border border-danger/60 px-3 text-[11px] font-semibold uppercase tracking-[0.12em] text-danger" @click="remove(pack)">{{ t("themes.confirmRemove") }}</button>
                <button type="button" class="h-9 px-2 text-[11px] font-semibold uppercase tracking-[0.12em] text-dim" @click="confirmRemoveId = null">{{ t("themes.cancel") }}</button>
              </template>
              <button v-else type="button" class="grid h-9 w-9 place-items-center border border-line text-dim transition-colors hover:border-danger hover:text-danger" :title="t('themes.remove')" @click="confirmRemoveId = pack.id"><Trash2 :size="14" /></button>
            </div>
          </div>
        </article>
      </div>

      <p v-if="theme.packs.length === 0" class="mt-4 border border-dashed border-line px-4 py-8 text-center text-sm text-muted">{{ t("themes.empty") }}</p>
    </section>

    <Teleport to="body">
      <Transition name="themes-modal">
        <div v-if="pending" class="fixed inset-0 z-[85] grid place-items-center bg-scrim p-3 sm:p-4" role="dialog" aria-modal="true" :aria-label="t('themes.securityTitle')" @pointerdown.self="pending = null">
          <div class="ak-frame flex max-h-[min(88vh,720px)] w-full max-w-lg flex-col overflow-hidden border border-line bg-surface">
            <header class="flex shrink-0 items-start gap-3 border-b border-line px-5 py-4">
              <span class="grid h-10 w-10 shrink-0 place-items-center bg-warning text-warning-fg"><ShieldAlert :size="20" /></span>
              <div class="min-w-0">
                <h3 class="text-sm font-bold uppercase tracking-[0.2em]">{{ t("themes.securityTitle") }}</h3>
                <p class="mt-1 truncate text-xs text-muted">{{ pending.name }}</p>
              </div>
            </header>

            <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-5 py-4">
              <dl class="grid gap-2 text-[13px]">
                <div class="flex items-baseline justify-between gap-4 border-b border-line pb-2"><dt class="shrink-0 font-semibold uppercase tracking-[0.14em] text-dim">{{ t("themes.author") }}</dt><dd class="min-w-0 truncate text-right text-fg">{{ pending.author || t("themes.unknownAuthor") }}</dd></div>
                <div v-if="pending.version" class="flex items-baseline justify-between gap-4 border-b border-line pb-2"><dt class="shrink-0 font-semibold uppercase tracking-[0.14em] text-dim">{{ t("themes.version") }}</dt><dd class="min-w-0 truncate text-right text-fg">{{ pending.version }}</dd></div>
                <div v-if="pending.category" class="flex items-baseline justify-between gap-4 border-b border-line pb-2"><dt class="shrink-0 font-semibold uppercase tracking-[0.14em] text-dim">{{ t("themes.category") }}</dt><dd class="min-w-0 truncate text-right text-fg">{{ pending.category }}</dd></div>
                <div v-if="pending.accents?.length" class="flex items-baseline justify-between gap-4 border-b border-line pb-2"><dt class="shrink-0 font-semibold uppercase tracking-[0.14em] text-dim">{{ t("themes.variants") }}</dt><dd class="min-w-0 truncate text-right text-fg">{{ t("themes.accentCount", { count: pending.accents.length }) }}</dd></div>
                <div v-if="pending.homepage" class="flex items-baseline justify-between gap-4 border-b border-line pb-2"><dt class="shrink-0 font-semibold uppercase tracking-[0.14em] text-dim">{{ t("themes.homepage") }}</dt><dd class="min-w-0 truncate text-right"><a class="text-accent hover:underline" :href="pending.homepage" target="_blank" rel="noreferrer noopener" @click.prevent="openUrl(pending.homepage!)">{{ pending.homepage }}</a></dd></div>
              </dl>
              <p v-if="pending.description" class="mt-4 text-sm leading-relaxed text-muted">{{ pending.description }}</p>

              <div class="mt-4 border-l-2 border-warning bg-warning/10 px-4 py-3">
                <p v-if="pending.css" class="flex items-center gap-2 text-[12px] font-bold uppercase tracking-[0.14em] text-warning"><ShieldAlert :size="14" />{{ pending.lyricsHtml ? t("themes.containsCssAndLyrics") : t("themes.containsCss") }}</p>
                <p v-else-if="pending.lyricsHtml" class="flex items-center gap-2 text-[12px] font-bold uppercase tracking-[0.14em] text-warning"><ShieldAlert :size="14" />{{ t("themes.containsLyrics") }}</p>
                <p v-else class="flex items-center gap-2 text-[12px] font-bold uppercase tracking-[0.14em] text-dim">{{ t("themes.noCss") }}</p>
                <p class="mt-2 text-xs leading-relaxed text-muted">{{ t("themes.securityWarning") }}</p>
                <p v-if="pending.lyricsHtml" class="mt-2 text-xs leading-relaxed text-muted">{{ t("themes.lyricsSecurityWarning") }}</p>
                <p v-if="pendingIsReplacement" class="mt-2 text-xs leading-relaxed text-warning">{{ t("themes.replaceWarning") }}</p>
              </div>
            </div>

            <footer class="flex shrink-0 items-center justify-end gap-2 border-t border-line px-5 py-4">
              <button type="button" class="h-10 border border-line px-4 text-[12px] font-semibold uppercase tracking-[0.16em] text-muted transition-colors hover:text-fg" @click="pending = null">{{ t("themes.cancel") }}</button>
              <button type="button" class="ak-clip-tr h-10 bg-accent px-5 text-[12px] font-bold uppercase tracking-[0.16em] text-accent-fg" @click="confirmInstall">{{ t("themes.installConfirm") }}</button>
            </footer>
          </div>
        </div>
      </Transition>
    </Teleport>
  </div>
</template>

<style scoped>
.themes-modal-enter-active,
.themes-modal-leave-active {
  transition: opacity 220ms ease;
}

.themes-modal-enter-from,
.themes-modal-leave-to {
  opacity: 0;
}
</style>
