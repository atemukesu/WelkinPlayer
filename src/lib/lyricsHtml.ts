/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

/**
 * Single-file HTML lyrics page support.
 *
 * A theme pack may ship `lyrics.html`. While that pack is active (and the AMLL
 * renderer is off), the default full-screen player is replaced by the page
 * inside a sandboxed iframe. The page is untrusted third-party content, so it
 * runs without same-origin access and talks to the app only through
 * `postMessage`. `buildLyricsDocument` injects a small bridge that exposes
 * `window.welkin` and applies the current theme tokens before the page's own
 * scripts run.
 */

export const LYRICS_BRIDGE_VERSION = 1;

/** The document message channel used by {@link buildLyricsDocument}. */
export const LYRICS_MESSAGE_SOURCE = "welkin-lyrics";

export interface LyricsBridgeTheme {
  id: string;
  mode: "light" | "dark";
  accent: string;
  tokens: Record<string, string>;
}

export interface LyricsBridgeTrack {
  id: number;
  title: string;
  artist: string;
  album: string;
  /** Cover image URL, normally already resolved to a `data:` URL by the parent. */
  cover: string;
  color: string;
  path: string;
  sourceId: string;
  durationText: string;
}

export interface LyricsBridgeWord {
  word: string;
  startTime: number;
  endTime: number;
  ruby?: Array<{ word: string; startTime: number; endTime: number }>;
}

export interface LyricsBridgeLine {
  id?: string;
  startTime: number;
  endTime: number;
  words: LyricsBridgeWord[];
  translatedLyric: string;
  romanLyric: string;
  isBG: boolean;
  isDuet: boolean;
}

export interface LyricsBridgeLyrics {
  status: string;
  hasLyrics: boolean;
  suppressed: boolean;
  lines: LyricsBridgeLine[];
}

export interface LyricsBridgeProgress {
  isPlaying: boolean;
  position: number;
  duration: number;
  progress: number;
  bufferedProgress: number;
  volume: number;
  muted: boolean;
  repeat: string;
  shuffle: boolean;
  orderLocked: boolean;
  activeIndex: number;
  activeIndices: number[];
  outputRate: number;
}

export interface LyricsBridgeSettings {
  lineSize: number;
  translationSize: number;
  lineSpacing: number;
  translate: boolean;
  ruby: boolean;
  fontWeight: number;
  fontFamilies: string[];
}

const BRIDGE_SCRIPT = String.raw`
(function () {
  "use strict";
  var state = { track: null, lyrics: null, progress: null, theme: null, settings: null };
  var listeners = [];
  var readySent = false;

  function applyTheme(theme) {
    if (!theme) return;
    var root = document.documentElement;
    root.style.colorScheme = theme.mode === "dark" ? "dark" : "light";
    root.setAttribute("data-mode", theme.mode || "");
    root.setAttribute("data-accent", theme.accent || "");
    if (theme.id) root.setAttribute("data-theme", theme.id);
    else root.removeAttribute("data-theme");
    var tokens = theme.tokens || {};
    Object.keys(tokens).forEach(function (name) {
      var value = tokens[name];
      if (typeof value === "string" && value) root.style.setProperty("--" + name, value);
    });
  }

  function publish(message) {
    if (message.type === "theme") {
      state.theme = message.theme;
      applyTheme(state.theme);
    } else if (message.type === "track") {
      state.track = message.track;
    } else if (message.type === "lyrics") {
      state.lyrics = message.lyrics;
    } else if (message.type === "progress") {
      state.progress = message.progress;
    } else if (message.type === "settings") {
      state.settings = message.settings;
    } else if (message.type === "state") {
      Object.keys(message.state || {}).forEach(function (key) { state[key] = message.state[key]; });
      applyTheme(state.theme);
    }
    listeners.slice().forEach(function (fn) {
      try { fn(state, message); } catch (error) { console.error(error); }
    });
    try {
      window.dispatchEvent(new CustomEvent("welkin:state", { detail: { state: state, message: message } }));
    } catch (error) { /* CustomEvent is unavailable in very old webviews. */ }
  }

  var api = {
    version: 1,
    get state() { return state; },
    get track() { return state.track; },
    get lyrics() { return state.lyrics; },
    get progress() { return state.progress; },
    get theme() { return state.theme; },
    get settings() { return state.settings; },
    onState: function (fn) {
      if (typeof fn !== "function") return function () {};
      listeners.push(fn);
      try { fn(state, { type: "init" }); } catch (error) { console.error(error); }
      return function () {
        var index = listeners.indexOf(fn);
        if (index >= 0) listeners.splice(index, 1);
      };
    },
    command: function (name, value) {
      window.parent.postMessage({
        source: "welkin-lyrics",
        type: "command",
        command: String(name),
        value: value,
      }, "*");
    }
  };
  api.close = function () { api.command("close"); };

  Object.defineProperty(window, "welkin", {
    value: api,
    enumerable: true,
    configurable: false,
    writable: false,
  });

  window.addEventListener("message", function (event) {
    if (event.source !== window.parent) return;
    var data = event.data;
    if (!data || data.source !== "welkin") return;
    publish(data);
  });

  // Escape is the guaranteed way out even when the page has no close button.
  window.addEventListener("keydown", function (event) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    api.command("close");
  }, true);

  function announce() {
    if (readySent) return;
    readySent = true;
    window.parent.postMessage({ source: "welkin-lyrics", type: "ready", version: 1 }, "*");
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", announce, { once: true });
  } else {
    announce();
  }

  var initial = window.__WELKIN_INITIAL_THEME__;
  if (initial) {
    state.theme = initial;
    applyTheme(initial);
  }
})();
`;

/** Escape a JSON payload for inline embedding inside a `<script>` element. */
function inlineJson(value: unknown): string {
  return JSON.stringify(value).replace(/</g, "\\u003c");
}

/**
 * Insert the bridge into a pack's HTML.
 *
 * The bridge goes right after `<head>` (or an equivalent location) so
 * `window.welkin` exists before the pack's own scripts run. The iframe is still
 * sandboxed; this only provides the message channel and initial theme tokens.
 */
export function buildLyricsDocument(html: string, theme: LyricsBridgeTheme | null): string {
  const initial = inlineJson(theme);
  const snippet = [
    '<meta name="color-scheme" content="light dark">',
    // Standard `hidden` behavior, guaranteed even when a page sets a competing
    // `display` rule for the same element. The bundled sample relies on this to
    // swap its cover placeholder for the real image.
    '<style>[hidden]{display:none!important}</style>',
    `<script>window.__WELKIN_INITIAL_THEME__=${initial};</script>`,
    `<script>${BRIDGE_SCRIPT}</script>`,
  ].join("");

  const head = /<head(?:\s[^>]*)?>/i.exec(html);
  if (head) {
    const at = head.index + head[0].length;
    return html.slice(0, at) + snippet + html.slice(at);
  }

  const root = /<html(?:\s[^>]*)?>/i.exec(html);
  if (root) {
    const at = root.index + root[0].length;
    return html.slice(0, at) + `<head>${snippet}</head>` + html.slice(at);
  }

  return `<!doctype html><html><head>${snippet}</head><body>${html}</body></html>`;
}
