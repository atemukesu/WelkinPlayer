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
 * any directory chosen by the developer. This module polls the selected pack
 * and re-applies it when `theme.json`, `theme.css` or `lyrics.html` changes,
 * without touching the installed pack list.
 *
 * Nothing here contacts the dev middleware in a production build: the UI is
 * hidden, and `resume()` is only called behind `import.meta.env.DEV`.
 */

import { reactive, watch } from "vue";
import { normalizeLyricsHtml, parseThemeManifestJson } from "./theme";
import type { ThemeManifest } from "./theme";
import { useThemeStore } from "../stores/theme";
import { developerMode } from "./developerMode";

const ENDPOINT = "/__welkin/theme-dev";
const STORAGE_KEY = "welkin-theme-dev";
const POLL_INTERVAL = 700;
/** Last used directory; also the default for the repo's own example packs. */
const DEFAULT_ROOT = "example/themes";

export type ThemeDevStatus = "idle" | "loading" | "watching" | "error";

export interface ThemeDevPack {
  /** Opaque key understood by the dev middleware. */
  key: string;
  /** Manifest id, or an empty string when the manifest is still invalid. */
  id: string;
  /** Manifest name, or the folder name while the manifest is invalid. */
  name: string;
  /** Directory shown in the UI, relative to the selected root. */
  dir: string;
  mtime: number;
}

export interface ThemeDevState {
  /** Directory currently scanned, as resolved by the dev server. */
  root: string;
  packs: ThemeDevPack[];
  key: string | null;
  status: ThemeDevStatus;
  error: string;
  updatedAt: number | null;
}

export const themeDev = reactive<ThemeDevState>({
  root: "",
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

interface StoredWatch {
  dir: string;
  key: string;
}

function readStoredWatch(): StoredWatch | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return null;
    try {
      const parsed = JSON.parse(raw) as Partial<StoredWatch>;
      if (typeof parsed?.dir === "string" && typeof parsed.key === "string") {
        return { dir: parsed.dir, key: parsed.key };
      }
    } catch {
      // Older builds stored only the pack key.
    }
    // Backwards compatibility with the key-only format.
    return { dir: DEFAULT_ROOT, key: raw };
  } catch {
    return null;
  }
}

function persistWatch(dir: string, key: string) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ dir, key } satisfies StoredWatch));
  } catch {
    // The preview still works for this session without persistence.
  }
}

function clearStoredWatch() {
  try {
    localStorage.removeItem(STORAGE_KEY);
  } catch {
    // Ignore unavailable storage.
  }
}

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

/** Re-scan `dir` and return the packs currently on disk. */
export async function refreshThemeDevPacks(dir: string): Promise<ThemeDevPack[]> {
  const data = await requestJson<{ dir: string; packs: ThemeDevPack[] }>(
    `/packs?dir=${encodeURIComponent(dir)}`,
  );
  themeDev.root = data.dir;
  themeDev.packs = data.packs;
  return data.packs;
}

async function fetchThemeDevPack(
  root: string,
  key: string,
): Promise<{ manifest: ThemeManifest; signature: string }> {
  const data = await requestJson<{ json: string; css: string; lyrics: string; mtime: number }>(
    `/pack?dir=${encodeURIComponent(root)}&key=${encodeURIComponent(key)}`,
  );
  const manifest = parseThemeManifestJson(data.json);
  if (data.css.trim()) {
    manifest.css = [manifest.css, data.css].filter(Boolean).join("\n\n");
  }
  if (data.lyrics.trim()) {
    manifest.lyricsHtml = normalizeLyricsHtml(data.lyrics);
  }
  return {
    manifest,
    // Include the text so two quick saves within the filesystem's mtime
    // resolution still count as a change.
    signature: `${data.mtime}\u0000${data.json}\u0000${data.css}\u0000${data.lyrics}`,
  };
}

async function poll(root: string, key: string, run: number) {
  try {
    const { manifest, signature } = await fetchThemeDevPack(root, key);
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

/** Begin watching `key` inside `root`; resolves once the first read finishes. */
export async function startThemeDev(root: string, key: string): Promise<void> {
  generation += 1;
  const run = generation;
  if (timer !== null) {
    clearInterval(timer);
    timer = null;
  }

  themeDev.root = root;
  themeDev.key = key;
  themeDev.status = "loading";
  themeDev.error = "";
  themeDev.updatedAt = null;
  fingerprint = "";
  persistWatch(root, key);

  await poll(root, key, run);
  if (run !== generation) return;
  timer = setInterval(() => void poll(root, key, run), POLL_INTERVAL);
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
  clearStoredWatch();
  useThemeStore().clearDevPack();
}

/** Resume a watcher left running before a reload during development. */
export async function resumeThemeDev(): Promise<void> {
  if (!themeDevAvailable || !developerMode.value) return;
  const stored = readStoredWatch();
  if (!stored) return;
  themeDev.root = stored.dir;
  try {
    // Re-list first so a moved or deleted pack surfaces as an error instead of
    // reviving stale UI state.
    await refreshThemeDevPacks(stored.dir);
    await startThemeDev(stored.dir, stored.key);
  } catch {
    // Never let a broken dev pack stop the app from booting.
  }
}

// Leaving developer mode must not leave a hot-reload preview applied.
watch(developerMode, (enabled) => {
  if (!enabled) stopThemeDev();
});

// Recreate the poller after Vite replaces this module during HMR.
if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    if (timer !== null) clearInterval(timer);
    timer = null;
  });
}
