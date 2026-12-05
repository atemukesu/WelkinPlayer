/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

/**
 * Theme model, validation and application.
 *
 * The app ships with a light/dark palette plus a small set of accent colours.
 * This module is the single source of truth for what a theme is allowed to
 * control, how a theme pack manifest is validated and how the result is written
 * to the document. `stores/theme.ts` owns the user's selection; `App.vue` only
 * mounts the store once.
 *
 * Theme packs are JSON manifests. They may redefine semantic surface tokens and
 * may ship custom CSS. Custom CSS is a deliberate escape hatch for components
 * that cannot be expressed with tokens yet; installing a pack therefore shows a
 * security warning in the UI.
 */

/** Interface brightness. */
export type ThemeMode = "light" | "dark";

/** Backwards-compatible alias used by the settings UI. */
export type Theme = ThemeMode;

/** Selectable accent colours. */
export type Accent = "amber" | "orange" | "cyan" | "red" | "green" | "blue";

export interface AccentDefinition {
  id: Accent;
  /** i18n key for the colour name. */
  key: string;
  /** Preview swatch / accent colour. */
  swatch: string;
  /** Text colour that stays legible on top of `swatch`. */
  foreground: string;
}

/** All accent colours in display order. */
export const accents: readonly AccentDefinition[] = [
  { id: "amber", key: "accent.amber", swatch: "#f0a500", foreground: "#101216" },
  { id: "orange", key: "accent.orange", swatch: "#ff6a00", foreground: "#ffffff" },
  { id: "cyan", key: "accent.cyan", swatch: "#00b8d4", foreground: "#101216" },
  { id: "red", key: "accent.red", swatch: "#e63946", foreground: "#ffffff" },
  { id: "green", key: "accent.green", swatch: "#16c79a", foreground: "#101216" },
  { id: "blue", key: "accent.blue", swatch: "#3d7dff", foreground: "#ffffff" },
];

/**
 * Semantic tokens a theme pack may override.
 *
 * Base variants (`variants.light` / `variants.dark`) cannot set accent tokens:
 * the user's accent choice survives a theme switch. Packs can opt into their
 * own accent palettes via `accents`, whose variants may additionally override
 * `--accent` and `--accent-fg` for a given mode.
 */
export const THEME_TOKEN_NAMES = [
  "bg",
  "surface",
  "elevated",
  "fg",
  "muted",
  "dim",
  "line",
  "line-strong",
  "hover",
  "active",
  "scrim",
  "shadow",
  "success",
  "success-fg",
  "warning",
  "warning-fg",
  "danger",
  "danger-fg",
  "info",
  "info-fg",
] as const;

export type ThemeToken = (typeof THEME_TOKEN_NAMES)[number];
export type ThemeTokens = Partial<Record<ThemeToken, string>>;
export type ThemeVariants = Partial<Record<ThemeMode, ThemeTokens>>;

/** Extra tokens a pack-declared accent variant may control. */
export const THEME_ACCENT_TOKEN_NAMES = ["accent", "accent-fg"] as const;

export type ThemeAccentToken = (typeof THEME_ACCENT_TOKEN_NAMES)[number];
export type ThemeAccentTokens = Partial<Record<ThemeToken | ThemeAccentToken, string>>;
export type ThemeAccentVariants = Partial<Record<ThemeMode, ThemeAccentTokens>>;

/** A selectable accent palette declared by a theme pack. */
export interface ThemeAccentDefinition {
  /** Stable id inside this pack. */
  id: string;
  /** Display name shown in the accent picker. */
  name: string;
  /** Preview swatch and default accent colour. */
  swatch: string;
  /** Text colour that stays legible on top of `swatch`. */
  foreground: string;
  /** Optional per-mode overrides, including `accent` / `accent-fg`. */
  variants?: ThemeAccentVariants;
}

/** A common shape used by the built-in accent picker and pack accents. */
export interface ThemeAccentOption {
  id: string;
  /** i18n key for a built-in accent. */
  key?: string;
  /** Display name for a pack accent. */
  name?: string;
  swatch: string;
  foreground: string;
}

const THEME_TOKEN_SET = new Set<string>(THEME_TOKEN_NAMES);
const THEME_ACCENT_TOKEN_SET = new Set<string>([...THEME_TOKEN_NAMES, ...THEME_ACCENT_TOKEN_NAMES]);

/** Storage keys. The first two predate theme packs and must stay stable. */
export const THEME_MODE_STORAGE_KEY = "welkin-theme";
export const ACCENT_STORAGE_KEY = "welkin-accent";
export const THEME_PACK_STORAGE_KEY = "welkin-theme-pack";
export const THEME_PACKS_STORAGE_KEY = "welkin-theme-packs";
export const THEME_PACK_ACCENTS_STORAGE_KEY = "welkin-theme-pack-accents";

/** Id of the built-in palette. No pack is active while this is selected. */
export const DEFAULT_THEME_ID = "default";

/** A parsed, validated theme-pack manifest. */
export interface ThemeManifest {
  /** Manifest schema version. Older `1` manifests are normalized to `2`. */
  schemaVersion: 2;
  /** Stable identifier, used for storage and de-duplication. */
  id: string;
  /** Human-readable name shown in the UI. */
  name: string;
  /** Who made the pack; always shown before installation. */
  author?: string;
  version?: string;
  description?: string;
  homepage?: string;
  /** Descriptive category chosen by the pack, e.g. "music" or "minimal". */
  category?: string;
  /** At least one mode must provide a token set. */
  variants: ThemeVariants;
  /** Accent palettes the pack exposes while it is active. */
  accents?: ThemeAccentDefinition[];
  /** Id of the accent selected by default. Falls back to the first accent. */
  defaultAccent?: string;
  /** Optional trusted CSS applied while the pack is active. */
  css?: string;
  /**
   * Optional single-file HTML that replaces the default full-screen lyrics page
   * while the pack is active. It runs in a sandboxed iframe (scripts allowed,
   * same-origin access denied) and talks to the app through `window.welkin`.
   */
  lyricsHtml?: string;
}

const MAX_ID_LENGTH = 64;
const MAX_NAME_LENGTH = 80;
const MAX_CATEGORY_LENGTH = 40;
const MAX_ACCENTS = 16;
const MAX_CSS_LENGTH = 256 * 1024;
const MAX_LYRICS_HTML_LENGTH = 512 * 1024;
const THEME_ID_PATTERN = /^[a-z0-9][a-z0-9._-]*$/;

/** Whether an arbitrary value is one of the supported accent ids. */
export function isAccent(value: unknown): value is Accent {
  return typeof value === "string" && accents.some((item) => item.id === value);
}

/** Read the persisted mode, falling back to light. */
export function readStoredThemeMode(): ThemeMode {
  try {
    return localStorage.getItem(THEME_MODE_STORAGE_KEY) === "dark" ? "dark" : "light";
  } catch {
    return "light";
  }
}

/** Read the persisted accent, falling back to amber. */
export function readStoredAccent(): Accent {
  try {
    const value = localStorage.getItem(ACCENT_STORAGE_KEY);
    return isAccent(value) ? value : "amber";
  } catch {
    return "amber";
  }
}

/** Read the persisted active theme-pack id, falling back to the built-in palette. */
export function readStoredThemeId(): string {
  try {
    return localStorage.getItem(THEME_PACK_STORAGE_KEY) || DEFAULT_THEME_ID;
  } catch {
    return DEFAULT_THEME_ID;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readOptionalString(value: unknown, maxLength: number): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  return trimmed.slice(0, maxLength);
}

function parseTokenMap<T extends string>(
  raw: unknown,
  label: string,
  allowed: ReadonlySet<string>,
): Partial<Record<T, string>> {
  if (!isRecord(raw)) {
    throw new Error(`theme manifest ${label} must be an object`);
  }
  const result: Partial<Record<T, string>> = {};
  for (const [key, value] of Object.entries(raw)) {
    if (!allowed.has(key)) {
      throw new Error(`theme manifest ${label} contains an unknown token: ${key}`);
    }
    if (typeof value !== "string" || !value.trim()) {
      throw new Error(`theme manifest token "${key}" must be a non-empty string`);
    }
    result[key as T] = value.trim();
  }
  if (Object.keys(result).length === 0) {
    throw new Error(`theme manifest ${label} cannot be empty`);
  }
  return result;
}

function parseTokens(raw: unknown, mode: ThemeMode): ThemeTokens {
  return parseTokenMap<ThemeToken>(raw, `variant "${mode}"`, THEME_TOKEN_SET);
}

function parseAccentTokens(raw: unknown, mode: ThemeMode): ThemeAccentTokens {
  return parseTokenMap<ThemeToken | ThemeAccentToken>(
    raw,
    `accent variant "${mode}"`,
    THEME_ACCENT_TOKEN_SET,
  );
}

function parseAccents(raw: unknown): ThemeAccentDefinition[] | undefined {
  if (raw === undefined) return undefined;
  if (!Array.isArray(raw)) {
    throw new Error("theme manifest accents must be an array");
  }
  if (raw.length > MAX_ACCENTS) {
    throw new Error(`theme manifest supports at most ${MAX_ACCENTS} accents`);
  }
  if (raw.length === 0) return undefined;

  const result: ThemeAccentDefinition[] = [];
  const seen = new Set<string>();
  for (const [index, item] of raw.entries()) {
    if (!isRecord(item)) {
      throw new Error(`theme manifest accent ${index + 1} must be an object`);
    }
    const id = typeof item.id === "string" ? item.id.trim().toLowerCase() : "";
    if (!id || id.length > MAX_ID_LENGTH || !THEME_ID_PATTERN.test(id)) {
      throw new Error(`theme manifest accent ${index + 1} has an invalid id`);
    }
    if (seen.has(id)) {
      throw new Error(`theme manifest contains a duplicate accent id: ${id}`);
    }
    seen.add(id);

    const name = typeof item.name === "string" ? item.name.trim() : "";
    if (!name || name.length > MAX_NAME_LENGTH) {
      throw new Error(`theme manifest accent "${id}" has an invalid name`);
    }

    const swatch = typeof item.swatch === "string" ? item.swatch.trim() : "";
    const foreground = typeof item.foreground === "string" ? item.foreground.trim() : "";
    if (!swatch || swatch.length > 64) {
      throw new Error(`theme manifest accent "${id}" has an invalid swatch`);
    }
    if (!foreground || foreground.length > 64) {
      throw new Error(`theme manifest accent "${id}" has an invalid foreground`);
    }

    const variants: ThemeAccentVariants = {};
    if (item.variants !== undefined) {
      if (!isRecord(item.variants)) {
        throw new Error(`theme manifest accent "${id}" variants must be an object`);
      }
      for (const mode of ["light", "dark"] as const) {
        const value = item.variants[mode];
        if (value === undefined) continue;
        variants[mode] = parseAccentTokens(value, mode);
      }
    }

    result.push({
      id,
      name,
      swatch,
      foreground,
      variants: Object.keys(variants).length ? variants : undefined,
    });
  }
  return result;
}

/**
 * Validate a custom lyrics page from any source (inline manifest, sibling
 * `lyrics.html`, or the dev middleware) and return a trimmed payload.
 */
export function normalizeLyricsHtml(value: string): string {
  if (value.length > MAX_LYRICS_HTML_LENGTH) {
    throw new Error("theme lyrics page is too large");
  }
  return value.trim() ? value : "";
}

/**
 * Parse and validate an untrusted manifest (a parsed JSON object).
 *
 * Throws with a user-readable message when the manifest cannot be used. The
 * returned object is a fresh, normalized copy safe to store and apply.
 */
export function parseThemeManifest(raw: unknown): ThemeManifest {
  if (!isRecord(raw)) {
    throw new Error("theme manifest must be a JSON object");
  }

  const schemaVersion = raw.schemaVersion ?? 1;
  if (schemaVersion !== 1 && schemaVersion !== 2) {
    throw new Error(`unsupported theme manifest version: ${String(schemaVersion)}`);
  }

  const id = typeof raw.id === "string" ? raw.id.trim().toLowerCase() : "";
  if (!id || id.length > MAX_ID_LENGTH || !THEME_ID_PATTERN.test(id)) {
    throw new Error("theme manifest has an invalid id");
  }
  if (id === DEFAULT_THEME_ID) {
    throw new Error("theme manifest id is reserved");
  }

  const name = typeof raw.name === "string" ? raw.name.trim() : "";
  if (!name || name.length > MAX_NAME_LENGTH) {
    throw new Error("theme manifest has an invalid name");
  }

  if (!isRecord(raw.variants)) {
    throw new Error("theme manifest variants must be an object");
  }

  const variants: ThemeVariants = {};
  for (const mode of ["light", "dark"] as const) {
    const value = raw.variants[mode];
    if (value === undefined) continue;
    variants[mode] = parseTokens(value, mode);
  }
  if (!variants.light && !variants.dark) {
    throw new Error("theme manifest must provide a light or dark variant");
  }

  const accents = parseAccents(raw.accents);
  const defaultAccent = readOptionalString(raw.defaultAccent, MAX_ID_LENGTH)?.toLowerCase();
  if (defaultAccent) {
    if (!accents?.some((accent) => accent.id === defaultAccent)) {
      throw new Error("theme manifest defaultAccent must match a declared accent");
    }
  }

  let css: string | undefined;
  if (raw.css !== undefined) {
    if (typeof raw.css !== "string") {
      throw new Error("theme manifest css must be a string");
    }
    if (raw.css.length > MAX_CSS_LENGTH) {
      throw new Error("theme manifest css is too large");
    }
    if (raw.css.trim()) css = raw.css;
  }

  let lyricsHtml: string | undefined;
  if (raw.lyricsHtml !== undefined) {
    if (typeof raw.lyricsHtml !== "string") {
      throw new Error("theme manifest lyricsHtml must be a string");
    }
    if (raw.lyricsHtml.trim()) lyricsHtml = normalizeLyricsHtml(raw.lyricsHtml);
  }

  return {
    schemaVersion: 2,
    id,
    name,
    author: readOptionalString(raw.author, MAX_NAME_LENGTH),
    version: readOptionalString(raw.version, MAX_NAME_LENGTH),
    description: readOptionalString(raw.description, 512),
    homepage: readOptionalString(raw.homepage, 2048),
    category: readOptionalString(raw.category, MAX_CATEGORY_LENGTH),
    variants,
    accents,
    defaultAccent: accents ? defaultAccent : undefined,
    css,
    lyricsHtml,
  };
}

/** Parse a theme manifest from JSON text. */
export function parseThemeManifestJson(text: string): ThemeManifest {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw new Error("theme manifest is not valid JSON");
  }
  return parseThemeManifest(raw);
}

/** Whether the pack has a token set for `mode`. */
export function themeSupportsMode(theme: ThemeManifest, mode: ThemeMode): boolean {
  return !!theme.variants[mode];
}

/** The variant to use for `mode`, falling back to the other mode. */
export function themeTokensForMode(theme: ThemeManifest, mode: ThemeMode): ThemeTokens | undefined {
  return theme.variants[mode] ?? theme.variants[mode === "light" ? "dark" : "light"];
}

/** The accent a pack selects when the user has not chosen one. */
export function themeDefaultAccent(theme: ThemeManifest): ThemeAccentDefinition | undefined {
  if (!theme.accents?.length) return undefined;
  return (
    (theme.defaultAccent && theme.accents.find((accent) => accent.id === theme.defaultAccent)) ||
    theme.accents[0]
  );
}

/** Find a pack accent by id, ignoring unknown ids. */
export function themeAccentById(
  theme: ThemeManifest,
  id: string | undefined,
): ThemeAccentDefinition | undefined {
  if (!theme.accents?.length) return undefined;
  return id ? theme.accents.find((accent) => accent.id === id) : undefined;
}

/** Options accepted when writing the appearance to a document. */
export interface ThemeAppearance {
  mode: ThemeMode;
  accent: Accent;
  /** The active pack, or `null` for the built-in palette. */
  theme?: ThemeManifest | null;
  /** Pack-declared accent currently selected, if any. */
  accentDefinition?: ThemeAccentDefinition | null;
}

/** Id of the stylesheet element used for a theme pack's optional CSS. */
const THEME_STYLE_ELEMENT_ID = "welkin-theme-css";

function applyThemeCss(css: string | undefined) {
  if (typeof document === "undefined") return;
  const existing = document.getElementById(THEME_STYLE_ELEMENT_ID);
  if (!css) {
    existing?.remove();
    return;
  }
  const style = existing instanceof HTMLStyleElement ? existing : document.createElement("style");
  if (!existing) {
    style.id = THEME_STYLE_ELEMENT_ID;
    // Keep pack CSS after the bundled stylesheet so it can override it.
    document.head.appendChild(style);
  }
  style.textContent = css;
}

/**
 * Write the appearance to the document root.
 *
 * Mode is expressed as the `dark` class, accent as `data-accent` and the active
 * pack as `data-theme`, mirroring the pre-boot snippet in `index.html`. Pack
 * tokens are applied as inline custom properties, which outrank the built-in
 * `:root` / `.dark` rules; switching back to the built-in palette removes them.
 */
export function applyThemeAppearance(appearance: ThemeAppearance, root?: HTMLElement) {
  if (typeof document === "undefined") return;
  const target = root ?? document.documentElement;
  const theme = appearance.theme ?? null;
  const accentDefinition = appearance.accentDefinition ?? null;
  const baseTokens = theme ? themeTokensForMode(theme, appearance.mode) : undefined;
  const accentTokens = accentDefinition?.variants?.[appearance.mode];
  const tokens: ThemeAccentTokens | undefined =
    baseTokens || accentTokens ? { ...baseTokens, ...accentTokens } : undefined;

  target.classList.toggle("dark", appearance.mode === "dark");
  target.dataset.accent = appearance.accent;
  if (theme) target.dataset.theme = theme.id;
  else delete target.dataset.theme;

  for (const token of THEME_TOKEN_NAMES) {
    const value = tokens?.[token];
    if (value) target.style.setProperty(`--${token}`, value);
    else target.style.removeProperty(`--${token}`);
  }

  // Pack accents are written inline so they outrank `html[data-accent]`.
  // Removing them restores the built-in accent selected above.
  if (accentDefinition) {
    const accent = accentTokens?.accent ?? accentDefinition.swatch;
    const foreground = accentTokens?.["accent-fg"] ?? accentDefinition.foreground;
    if (accent) target.style.setProperty("--accent", accent);
    else target.style.removeProperty("--accent");
    if (foreground) target.style.setProperty("--accent-fg", foreground);
    else target.style.removeProperty("--accent-fg");
  } else {
    target.style.removeProperty("--accent");
    target.style.removeProperty("--accent-fg");
  }

  applyThemeCss(theme?.css);
}
