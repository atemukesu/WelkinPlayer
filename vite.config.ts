/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

import { defineConfig } from "vite";
import type { Plugin } from "vite";
import vue from "@vitejs/plugin-vue";
import tailwindcss from "@tailwindcss/vite";
// @ts-expect-error type error without @types/node package
import process from "node:process";
// @ts-expect-error type error without @types/node package
import { homedir, tmpdir } from "node:os";
// @ts-expect-error type error without @types/node package
import { promises as fs } from "node:fs";
// @ts-expect-error type error without @types/node package
import path from "node:path";
const host = process.env.TAURI_DEV_HOST;

/** URL prefix for the dev-only theme-pack hot-reload endpoints. */
const THEME_DEV_ROUTE = "/__welkin/theme-dev";

/**
 * Resolve the developer-selected directory. Absolute paths are used as-is;
 * relative paths are resolved from the project root so the default
 * `example/themes` keeps working without extra configuration.
 */
function resolveThemeDevRoot(raw: string | null): string {
  const value = raw?.trim();
  if (!value) throw new Error("missing theme directory");
  return path.resolve(process.cwd(), value);
}

async function fileMtime(file: string): Promise<number> {
  try {
    return (await fs.stat(file)).mtimeMs;
  } catch {
    return 0;
  }
}

async function readThemeDevPack(root: string, relative: string) {
  const safeRelative = relative === "." ? "" : relative;
  const dir = path.resolve(root, safeRelative);
  if (dir !== root && !dir.startsWith(root + path.sep)) {
    throw new Error("invalid theme pack path");
  }
  const manifestPath = path.join(dir, "theme.json");
  const cssPath = path.join(dir, "theme.css");
  const lyricsPath = path.join(dir, "lyrics.html");
  const json = await fs.readFile(manifestPath, "utf8");
  let css = "";
  try {
    css = await fs.readFile(cssPath, "utf8");
  } catch {
    // theme.css is optional.
  }
  let lyrics = "";
  try {
    lyrics = await fs.readFile(lyricsPath, "utf8");
  } catch {
    // lyrics.html is optional.
  }
  const mtime = Math.max(
    await fileMtime(manifestPath),
    await fileMtime(cssPath),
    await fileMtime(lyricsPath),
  );
  return { json, css, lyrics, mtime };
}

interface ThemeDevPackSummary {
  key: string;
  id: string;
  name: string;
  dir: string;
  mtime: number;
}

/**
 * Find packs directly inside `root` and one directory below it. Selecting the
 * pack folder itself and selecting a parent folder are both supported.
 */
async function listThemeDevPacks(root: string): Promise<ThemeDevPackSummary[]> {
  const names = await fs.readdir(root);
  const candidates = [""];
  for (const name of names) {
    if (name.startsWith(".")) continue;
    try {
      const stat = await fs.stat(path.join(root, name));
      if (stat.isDirectory()) candidates.push(name);
    } catch {
      // A directory can disappear while scanning.
    }
  }

  const packs: ThemeDevPackSummary[] = [];
  for (const relative of candidates) {
    const dir = path.resolve(root, relative);
    const manifestPath = path.join(dir, "theme.json");
    try {
      await fs.access(manifestPath);
    } catch {
      continue;
    }
    let id = "";
    let name = relative || path.basename(root);
    try {
      const parsed = JSON.parse(await fs.readFile(manifestPath, "utf8"));
      if (parsed && typeof parsed.id === "string") id = parsed.id;
      if (parsed && typeof parsed.name === "string") name = parsed.name;
    } catch {
      // A half-written manifest is still listed so the error is visible.
    }
    const mtime = Math.max(
      await fileMtime(manifestPath),
      await fileMtime(path.join(dir, "theme.css")),
      await fileMtime(path.join(dir, "lyrics.html")),
    );
    packs.push({
      key: relative || ".",
      id,
      name,
      dir: relative || ".",
      mtime,
    });
  }
  return packs.sort((a, b) => a.dir.localeCompare(b.dir));
}

/**
 * Serve unpacked theme packs from a directory chosen in the UI.
 *
 * Theme packs are normally installed from a file and copied into localStorage.
 * During development that makes every CSS tweak a reinstall. This middleware
 * reads an absolute directory supplied by the developer and never exists in a
 * production build. Pack CSS is intentionally not sandboxed beyond that: the
 * developer already has full local access.
 */
function themeDevPlugin(): Plugin {
  return {
    name: "welkin-theme-dev",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use(THEME_DEV_ROUTE, (req, res) => {
        const send = (status: number, body: unknown) => {
          res.statusCode = status;
          res.setHeader("Content-Type", "application/json; charset=utf-8");
          res.setHeader("Cache-Control", "no-store");
          res.end(JSON.stringify(body));
        };

        void (async () => {
          const [pathname, query = ""] = (req.url ?? "/").split("?");
          const params = new URLSearchParams(query);
          let root: string;
          try {
            root = resolveThemeDevRoot(params.get("dir"));
          } catch (error) {
            send(400, { error: error instanceof Error ? error.message : String(error) });
            return;
          }

          try {
            if (pathname === "/packs") {
              send(200, { dir: root, packs: await listThemeDevPacks(root) });
              return;
            }
            if (pathname === "/pack") {
              const key = params.get("key");
              if (!key) {
                send(400, { error: "missing theme pack key" });
                return;
              }
              send(200, await readThemeDevPack(root, key));
              return;
            }
            send(404, { error: "not found" });
          } catch (error) {
            send(500, { error: error instanceof Error ? error.message : String(error) });
          }
        })();
      });
    },
  };
}

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: [vue(), tailwindcss(), themeDevPlugin()],

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
    fs: {
      // Covers are served through Vite's /@fs route in dev (see
      // `localFileUrl` in src/lib/remote.ts). The cache directory lives under
      // the home directory by default, but users may point it anywhere.
      allow: [process.cwd(), homedir(), tmpdir()],
    },
  },
}));
