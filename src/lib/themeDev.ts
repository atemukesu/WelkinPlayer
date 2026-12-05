/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

/**
 * Dev-only theme-pack hot reload.
 *
 * Theme packs are normally installed from a file and copied into localStorage,
 * which makes iterating on a pack slow. While the Vite dev server runs, a small
 * middleware (`themeDevPlugin` in `vite.config.ts`) exposes unpacked packs from
 * `example/themes` and any directory listed in `WELKIN_THEME_DEV_DIRS`. This
 * module polls the selected pack and re-applies it when `theme.json` or
 * `theme.css` changes, without touching the installed pack list.
 *
 * Nothing here contacts the dev middleware in a production build: the UI is
 * hidden, and `resume()` is only called behind `import.meta.env.DEV`.
 */

import { reactive } from "vue";
import { parseThemeManifestJson } from "./theme";
import type { ThemeManifest } from "./theme";
import { useThemeStore } from "../stores/theme";

const ENDPOINT = "/__welkin/theme-dev";
const STORAGE_KEY = "welkin-theme-dev";
const POLL_INTERVAL = 700;

export type ThemeDevStatus = "idle" | "loading" | "watching" | "error";

export interface ThemeDevPack {
  /** Opaque key understood by the dev middleware. */
  key: string;
  /** Manifest id, or an empty string when the manifest is still invalid. */
  id: string;
  /** Manifest name, or the folder name while the manifest is invalid. */
  name: string;
  /** Repository-relative directory shown in the UI. */
  dir: string;
  mtime: number;
}

export interface ThemeDevState {
  packs: ThemeDevPack[];
  key: string | null;
  status: ThemeDevStatus;
  error: string;
  updatedAt: number | null;
}

export const themeDev = reactive<ThemeDevState>({
  packs: [],
  key: null,
  status: "idle",
  error: "",
  updatedAt: null,
});

export const themeDevAvailable = import.meta.env.DEV;

let timer: ReturnType<typeof setInterval> | null = null;
let fingerprint = "";
let generation = 0;

async function requestJson<T>(path: string): Promise<T> {
  const response = await fetch(`${ENDPOINT}${path}`, { cache: "no-store" });
  if (!response.ok) {
    const text = await response.text().catch(() => "");
    let message = text;
    try {
      const parsed = JSON.parse(text) as { error?: unknown };
      if (typeof parsed.error === "string") message = parsed.error;
    } catch {
      // Plain-text errors are used as-is.
    }
    throw new Error(message || `${response.status} ${response.statusText}`);
  }
  return (await response.json()) as T;
}

/** Re-scan the dev roots and return the packs currently on disk. */
export async function refreshThemeDevPacks(): Promise<ThemeDevPack[]> {
  const data = await requestJson<{ packs: ThemeDevPack[] }>("/packs");
  themeDev.packs = data.packs;
  return data.packs;
}

async function fetchThemeDevPack(key: string): Promise<{ manifest: ThemeManifest; signature: string }> {
  const data = await requestJson<{ json: string; css: string; mtime: number }>(
    `/pack?key=${encodeURIComponent(key)}`,
  );
  const manifest = parseThemeManifestJson(data.json);
  if (data.css.trim()) {
    manifest.css = [manifest.css, data.css].filter(Boolean).join("\n\n");
  }
  return {
    manifest,
    // Include the text so two quick saves within the filesystem's mtime
    // resolution still count as a change.
    signature: `${data.mtime}\u0000${data.json}\u0000${data.css}`,
  };
}

async function poll(key: string, run: number) {
  try {
    const { manifest, signature } = await fetchThemeDevPack(key);
    if (run !== generation) return;
    if (signature !== fingerprint) {
      fingerprint = signature;
      useThemeStore().applyDevPack(manifest);
      themeDev.updatedAt = Date.now();
    }
    themeDev.status = "watching";
    themeDev.error = "";
  } catch (error) {
    if (run !== generation) return;
    // Keep the last valid preview on screen; only surface the failure.
    themeDev.status = "error";
    themeDev.error = error instanceof Error ? error.message : String(error);
  }
}

/** Begin watching `key`; resolves once the first read succeeds or fails. */
export async function startThemeDev(key: string): Promise<void> {
  generation += 1;
  const run = generation;
  if (timer !== null) {
    clearInterval(timer);
    timer = null;
  }

  themeDev.key = key;
  themeDev.status = "loading";
  themeDev.error = "";
  themeDev.updatedAt = null;
  fingerprint = "";
  try {
    localStorage.setItem(STORAGE_KEY, key);
  } catch {
    // The preview still works for this session without persistence.
  }

  await poll(key, run);
  if (run !== generation) return;
  timer = setInterval(() => void poll(key, run), POLL_INTERVAL);
}

/** Stop watching and restore the installed theme selection. */
export function stopThemeDev(): void {
  generation += 1;
  if (timer !== null) {
    clearInterval(timer);
    timer = null;
  }
  themeDev.key = null;
  themeDev.status = "idle";
  themeDev.error = "";
  themeDev.updatedAt = null;
  fingerprint = "";
  try {
    localStorage.removeItem(STORAGE_KEY);
  } catch {
    // Ignore unavailable storage.
  }
  useThemeStore().clearDevPack();
}

/** Resume a watcher left running before a reload during development. */
export async function resumeThemeDev(): Promise<void> {
  if (!themeDevAvailable) return;
  let key: string | null = null;
  try {
    key = localStorage.getItem(STORAGE_KEY);
  } catch {
    key = null;
  }
  if (!key) return;
  try {
    await startThemeDev(key);
  } catch {
    // Never let a broken dev pack stop the app from booting.
  }
}

// Recreate the poller after Vite replaces this module during HMR.
if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    if (timer !== null) clearInterval(timer);
    timer = null;
  });
}
