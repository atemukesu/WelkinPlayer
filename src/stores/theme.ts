/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

import { computed, ref, watchEffect } from "vue";
import { defineStore } from "pinia";
import {
  ACCENT_STORAGE_KEY,
  DEFAULT_THEME_ID,
  THEME_MODE_STORAGE_KEY,
  THEME_PACKS_STORAGE_KEY,
  THEME_PACK_ACCENTS_STORAGE_KEY,
  THEME_PACK_STORAGE_KEY,
  accents as accentPalette,
  applyThemeAppearance,
  isAccent,
  parseThemeManifest,
  readStoredAccent,
  readStoredThemeId,
  readStoredThemeMode,
  themeAccentById,
  themeDefaultAccent,
  themeSupportsMode,
} from "../lib/theme";
import type {
  Accent,
  ThemeAccentDefinition,
  ThemeAccentOption,
  ThemeManifest,
  ThemeMode,
} from "../lib/theme";

/** Read installed packs, discarding entries that no longer validate. */
function loadPacks(): ThemeManifest[] {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(THEME_PACKS_STORAGE_KEY) ?? "[]");
    if (!Array.isArray(raw)) return [];
    const result: ThemeManifest[] = [];
    const seen = new Set<string>();
    for (const item of raw) {
      try {
        const manifest = parseThemeManifest(item);
        if (seen.has(manifest.id)) continue;
        seen.add(manifest.id);
        result.push(manifest);
      } catch {
        // A corrupt entry must not take the whole catalog down.
      }
    }
    return result;
  } catch {
    return [];
  }
}

/** Read the per-pack accent choices. Unknown/corrupt values fall back silently. */
function loadAccentChoices(): Record<string, string> {
  try {
    const raw: unknown = JSON.parse(
      localStorage.getItem(THEME_PACK_ACCENTS_STORAGE_KEY) ?? "{}",
    );
    if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return {};
    const result: Record<string, string> = {};
    for (const [key, value] of Object.entries(raw)) {
      if (typeof value === "string" && value) result[key] = value;
    }
    return result;
  } catch {
    return {};
  }
}

/**
 * Theme selection and installed theme packs.
 *
 * Everything here is client-local (like the rest of the appearance settings):
 * themes differ per device, so they are never written to the synced profile.
 */
export const useThemeStore = defineStore("theme", () => {
  const mode = ref<ThemeMode>(readStoredThemeMode());
  /** Built-in accent choice. Packs with declared accents use their own instead. */
  const accent = ref<Accent>(readStoredAccent());
  const packs = ref<ThemeManifest[]>(loadPacks());
  const activeId = ref(readStoredThemeId());
  const accentChoices = ref<Record<string, string>>(loadAccentChoices());
  /** A pack loaded from disk by the dev-only hot-reload watcher, if any. */
  const devPack = ref<ThemeManifest | null>(null);
  const devActive = ref(false);

  const activePack = computed(() => {
    if (activeId.value === DEFAULT_THEME_ID) return null;
    return packs.value.find((pack) => pack.id === activeId.value) ?? null;
  });

  /**
   * The pack actually applied to the document. A hot-reloaded dev pack takes
   * precedence without ever replacing the installed pack that will be restored
   * when the watcher stops.
   */
  const appliedPack = computed(() =>
    devActive.value && devPack.value ? devPack.value : activePack.value,
  );

  const isDefaultActive = computed(() => appliedPack.value === null);

  /** Accent selected by the active pack, or null when it declares none. */
  const selectedPackAccent = computed<ThemeAccentDefinition | null>(() => {
    const pack = appliedPack.value;
    if (!pack?.accents?.length) return null;
    const saved = accentChoices.value[pack.id];
    return themeAccentById(pack, saved) ?? themeDefaultAccent(pack) ?? null;
  });

  /** Accent options shown by the appearance UI for the current theme. */
  const accentOptions = computed<ThemeAccentOption[]>(() => {
    const pack = appliedPack.value;
    if (pack?.accents?.length) {
      return pack.accents.map((item) => ({
        id: item.id,
        name: item.name,
        swatch: item.swatch,
        foreground: item.foreground,
      }));
    }
    return accentPalette.map((item) => ({
      id: item.id,
      key: item.key,
      swatch: item.swatch,
      foreground: item.foreground,
    }));
  });

  const activeAccentId = computed(() => selectedPackAccent.value?.id ?? accent.value);

  function apply() {
    applyThemeAppearance({
      mode: mode.value,
      accent: accent.value,
      theme: appliedPack.value,
      accentDefinition: selectedPackAccent.value,
    });
  }

  function persist() {
    try {
      localStorage.setItem(THEME_MODE_STORAGE_KEY, mode.value);
      localStorage.setItem(ACCENT_STORAGE_KEY, accent.value);
      // Persist the installed selection, never the transient dev preview.
      localStorage.setItem(THEME_PACK_STORAGE_KEY, activePack.value?.id ?? DEFAULT_THEME_ID);
      localStorage.setItem(THEME_PACKS_STORAGE_KEY, JSON.stringify(packs.value));
      localStorage.setItem(THEME_PACK_ACCENTS_STORAGE_KEY, JSON.stringify(accentChoices.value));
    } catch {
      // Storage can be unavailable in private browsing; the session still works.
    }
  }

  /** Apply an unpacked pack from the dev watcher without installing it. */
  function applyDevPack(manifest: ThemeManifest) {
    devPack.value = manifest;
    devActive.value = true;
    // Keep the preview renderable if the edited manifest drops the current mode.
    if (!themeSupportsMode(manifest, mode.value)) {
      mode.value = manifest.variants.light ? "light" : "dark";
    }
  }

  /** Stop previewing the dev pack and restore the installed selection. */
  function clearDevPack() {
    devPack.value = null;
    devActive.value = false;
  }

  /** Choose an accent from the pack's declared variants, or a built-in one. */
  function setAccent(id: string) {
    const pack = appliedPack.value;
    if (pack?.accents?.length) {
      if (!pack.accents.some((item) => item.id === id)) return;
      accentChoices.value = { ...accentChoices.value, [pack.id]: id };
      return;
    }
    if (isAccent(id)) accent.value = id;
  }

  /** The accent a pack would use, including a previously saved per-pack choice. */
  function accentForPack(id: string): ThemeAccentDefinition | undefined {
    const pack = packs.value.find((item) => item.id === id);
    if (!pack) return undefined;
    return themeAccentById(pack, accentChoices.value[id]) ?? themeDefaultAccent(pack);
  }

  /** Install or replace a pack. Returns the installed manifest. */
  function installPack(manifest: ThemeManifest, activate = true) {
    const next = packs.value.filter((pack) => pack.id !== manifest.id);
    next.push(manifest);
    packs.value = next;
    if (activate) activatePack(manifest.id);
    return manifest;
  }

  /** Remove a pack; if it was active, fall back to the built-in palette. */
  function uninstallPack(id: string) {
    packs.value = packs.value.filter((pack) => pack.id !== id);
    if (accentChoices.value[id] !== undefined) {
      const next = { ...accentChoices.value };
      delete next[id];
      accentChoices.value = next;
    }
    if (devPack.value?.id === id) clearDevPack();
    if (activeId.value === id) activeId.value = DEFAULT_THEME_ID;
  }

  /** Activate a pack, forcing the mode it can actually render. */
  function activatePack(id: string) {
    // Applying any installed theme ends a dev preview.
    clearDevPack();
    if (id === DEFAULT_THEME_ID) {
      activeId.value = DEFAULT_THEME_ID;
      return;
    }
    const pack = packs.value.find((item) => item.id === id);
    if (!pack) return;
    if (!themeSupportsMode(pack, mode.value)) {
      mode.value = pack.variants.light ? "light" : "dark";
    }
    activeId.value = pack.id;
  }

  /** Switch back to the built-in palette without uninstalling anything. */
  function useDefaultTheme() {
    clearDevPack();
    activeId.value = DEFAULT_THEME_ID;
  }

  // Apply immediately on boot (the pre-boot snippet in index.html handles the
  // first paint) and on every change; persist alongside.
  watchEffect(() => {
    apply();
    persist();
  });

  return {
    mode,
    accent,
    packs,
    activeId,
    activePack,
    appliedPack,
    isDefaultActive,
    selectedPackAccent,
    accentOptions,
    activeAccentId,
    accentForPack,
    setAccent,
    installPack,
    uninstallPack,
    activatePack,
    useDefaultTheme,
    applyDevPack,
    clearDevPack,
    apply,
  };
});
