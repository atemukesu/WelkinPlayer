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
  THEME_PACK_STORAGE_KEY,
  applyThemeAppearance,
  parseThemeManifest,
  readStoredAccent,
  readStoredThemeId,
  readStoredThemeMode,
  themeSupportsMode,
} from "../lib/theme";
import type { Accent, ThemeManifest, ThemeMode } from "../lib/theme";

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

/**
 * Theme selection and installed theme packs.
 *
 * Everything here is client-local (like the rest of the appearance settings):
 * themes differ per device, so they are never written to the synced profile.
 */
export const useThemeStore = defineStore("theme", () => {
  const mode = ref<ThemeMode>(readStoredThemeMode());
  const accent = ref<Accent>(readStoredAccent());
  const packs = ref<ThemeManifest[]>(loadPacks());
  const activeId = ref(readStoredThemeId());

  const activePack = computed(() => {
    if (activeId.value === DEFAULT_THEME_ID) return null;
    return packs.value.find((pack) => pack.id === activeId.value) ?? null;
  });

  /** The pack actually applied to the document (falls back to the built-in palette). */
  const appliedPack = computed(() => activePack.value);

  const isDefaultActive = computed(() => appliedPack.value === null);

  function apply() {
    applyThemeAppearance({ mode: mode.value, accent: accent.value, theme: appliedPack.value });
  }

  function persist() {
    try {
      localStorage.setItem(THEME_MODE_STORAGE_KEY, mode.value);
      localStorage.setItem(ACCENT_STORAGE_KEY, accent.value);
      localStorage.setItem(THEME_PACK_STORAGE_KEY, appliedPack.value?.id ?? DEFAULT_THEME_ID);
      localStorage.setItem(THEME_PACKS_STORAGE_KEY, JSON.stringify(packs.value));
    } catch {
      // Storage can be unavailable in private browsing; the session still works.
    }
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
    if (activeId.value === id) activeId.value = DEFAULT_THEME_ID;
  }

  /** Activate a pack, forcing the mode it can actually render. */
  function activatePack(id: string) {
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
    isDefaultActive,
    installPack,
    uninstallPack,
    activatePack,
    useDefaultTheme,
    apply,
  };
});
