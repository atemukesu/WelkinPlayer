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

/** Directories scanned for unpacked theme packs while the dev server runs. */
function themeDevRoots(): string[] {
  const roots = [path.resolve(process.cwd(), "example/themes")];
  const extra = process.env.WELKIN_THEME_DEV_DIRS;
  if (extra) {
    for (const entry of extra.split(path.delimiter)) {
      if (entry.trim()) roots.push(path.resolve(entry.trim()));
    }
  }
  return [...new Set(roots)];
}

async function fileMtime(file: string): Promise<number> {
  try {
    return (await fs.stat(file)).mtimeMs;
  } catch {
    return 0;
  }
}

async function readThemeDevPack(root: string, relative: string) {
  const dir = path.resolve(root, relative);
  if (dir !== root && !dir.startsWith(root + path.sep)) {
    throw new Error("invalid theme pack path");
  }
  const manifestPath = path.join(dir, "theme.json");
  const cssPath = path.join(dir, "theme.css");
  const json = await fs.readFile(manifestPath, "utf8");
  let css = "";
  try {
    css = await fs.readFile(cssPath, "utf8");
  } catch {
    // theme.css is optional.
  }
  const mtime = Math.max(await fileMtime(manifestPath), await fileMtime(cssPath));
  return { json, css, mtime };
}

interface ThemeDevPackSummary {
  key: string;
  id: string;
  name: string;
  dir: string;
  mtime: number;
}

async function listThemeDevPacks(roots: string[]): Promise<ThemeDevPackSummary[]> {
  const packs: ThemeDevPackSummary[] = [];
  for (const [index, root] of roots.entries()) {
    let names: string[];
    try {
      names = await fs.readdir(root);
    } catch {
      continue;
    }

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
      );
      const relativeDir = path.relative(process.cwd(), dir);
      packs.push({
        key: JSON.stringify([index, relative]),
        id,
        name,
        dir: relativeDir.startsWith("..") ? dir : relativeDir || ".",
        mtime,
      });
    }
  }
  return packs;
}

/**
 * Serve unpacked theme packs from disk while the dev server runs.
 *
 * Theme packs are normally installed from a file and copied into localStorage.
 * During development that makes every CSS tweak a reinstall. This middleware
 * exposes the example packs (plus any directory in `WELKIN_THEME_DEV_DIRS`) so
 * the frontend can poll and re-apply them. It is never present in a build.
 */
function themeDevPlugin(): Plugin {
  return {
    name: "welkin-theme-dev",
    apply: "serve",
    configureServer(server) {
      const roots = themeDevRoots();
      server.middlewares.use(THEME_DEV_ROUTE, (req, res) => {
        const send = (status: number, body: unknown) => {
          res.statusCode = status;
          res.setHeader("Content-Type", "application/json; charset=utf-8");
          res.setHeader("Cache-Control", "no-store");
          res.end(JSON.stringify(body));
        };

        void (async () => {
          const [pathname, query = ""] = (req.url ?? "/").split("?");
          try {
            if (pathname === "/packs") {
              send(200, { packs: await listThemeDevPacks(roots) });
              return;
            }
            if (pathname === "/pack") {
              const key = new URLSearchParams(query).get("key");
              if (!key) {
                send(400, { error: "missing theme pack key" });
                return;
              }
              let decoded: unknown;
              try {
                decoded = JSON.parse(key);
              } catch {
                send(400, { error: "invalid theme pack key" });
                return;
              }
              if (!Array.isArray(decoded) || decoded.length !== 2) {
                send(400, { error: "invalid theme pack key" });
                return;
              }
              const [index, relative] = decoded;
              if (!Number.isInteger(index) || typeof relative !== "string" || !roots[index]) {
                send(404, { error: "unknown theme pack" });
                return;
              }
              send(200, await readThemeDevPack(roots[index], relative));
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
