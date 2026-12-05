/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

/**
 * Read a theme pack from a user-selected file.
 *
 * A pack is either a single `.json` manifest, or a `.zip` archive containing
 * `theme.json` (required) and `theme.css` (optional). Zip entries are read with
 * the platform's `DecompressionStream`; unsupported compression methods are
 * rejected with a readable error.
 */

import { normalizeLyricsHtml, parseThemeManifestJson } from "./theme";
import type { ThemeManifest } from "./theme";

/** Refuse packs above this size before reading them into memory. */
const MAX_PACK_BYTES = 8 * 1024 * 1024;

interface ZipEntry {
  name: string;
  method: number;
  compressedSize: number;
  localHeaderOffset: number;
}

function decodeName(bytes: Uint8Array): string {
  return new TextDecoder().decode(bytes).replace(/\\/g, "/");
}

function findEndOfCentralDirectory(view: DataView): number {
  const min = Math.max(0, view.byteLength - 22 - 0xffff);
  for (let offset = view.byteLength - 22; offset >= min; offset -= 1) {
    if (view.getUint32(offset, true) === 0x06054b50) return offset;
  }
  return -1;
}

function readCentralDirectory(bytes: Uint8Array, view: DataView): ZipEntry[] {
  const eocd = findEndOfCentralDirectory(view);
  if (eocd < 0) throw new Error("theme pack is not a valid zip archive");

  const entryCount = view.getUint16(eocd + 10, true);
  const directoryOffset = view.getUint32(eocd + 16, true);
  const entries: ZipEntry[] = [];
  let offset = directoryOffset;

  for (let index = 0; index < entryCount; index += 1) {
    if (offset + 46 > bytes.length || view.getUint32(offset, true) !== 0x02014b50) break;
    const method = view.getUint16(offset + 10, true);
    const compressedSize = view.getUint32(offset + 20, true);
    const nameLength = view.getUint16(offset + 28, true);
    const extraLength = view.getUint16(offset + 30, true);
    const commentLength = view.getUint16(offset + 32, true);
    const localHeaderOffset = view.getUint32(offset + 42, true);
    const nameStart = offset + 46;
    const name = decodeName(bytes.subarray(nameStart, nameStart + nameLength));
    entries.push({ name, method, compressedSize, localHeaderOffset });
    offset = nameStart + nameLength + extraLength + commentLength;
  }

  return entries;
}

async function extractEntry(bytes: Uint8Array, view: DataView, entry: ZipEntry): Promise<Uint8Array> {
  const offset = entry.localHeaderOffset;
  if (offset + 30 > bytes.length || view.getUint32(offset, true) !== 0x04034b50) {
    throw new Error(`theme pack entry is corrupt: ${entry.name}`);
  }
  const nameLength = view.getUint16(offset + 26, true);
  const extraLength = view.getUint16(offset + 28, true);
  const start = offset + 30 + nameLength + extraLength;
  const end = start + entry.compressedSize;
  if (end > bytes.length) throw new Error(`theme pack entry is truncated: ${entry.name}`);
  const data = bytes.slice(start, end);

  if (entry.method === 0) return data;
  if (entry.method !== 8) {
    throw new Error(`theme pack uses unsupported compression (${entry.method})`);
  }

  const Ctor = (globalThis as unknown as {
    DecompressionStream?: new (format: string) => TransformStream<Uint8Array, Uint8Array>;
  }).DecompressionStream;
  if (!Ctor) throw new Error("this platform cannot unpack deflated theme packs");

  const stream = new Blob([data]).stream().pipeThrough(new Ctor("deflate-raw"));
  return new Uint8Array(await new Response(stream).arrayBuffer());
}

function findEntry(entries: ZipEntry[], filename: string): ZipEntry | undefined {
  const lower = filename.toLowerCase();
  return (
    entries.find((entry) => entry.name.toLowerCase() === lower) ??
    entries.find((entry) => entry.name.toLowerCase().endsWith(`/${lower}`))
  );
}

async function readZipPack(bytes: Uint8Array): Promise<ThemeManifest> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const entries = readCentralDirectory(bytes, view);

  const manifestEntry = findEntry(entries, "theme.json");
  if (!manifestEntry) throw new Error("theme pack does not contain theme.json");

  const manifestText = new TextDecoder().decode(await extractEntry(bytes, view, manifestEntry));
  const manifest = parseThemeManifestJson(manifestText);

  // A sibling theme.css is concatenated with any inline css so packs can keep
  // styles in a normal stylesheet file inside the archive.
  const cssEntry = findEntry(entries, "theme.css");
  if (cssEntry) {
    const css = new TextDecoder().decode(await extractEntry(bytes, view, cssEntry));
    if (css.trim()) manifest.css = [manifest.css, css].filter(Boolean).join("\n\n");
  }

  // A sibling lyrics.html becomes the pack's custom full-screen lyrics page.
  // It is embedded in the manifest so installed packs remain a single value in
  // localStorage and the same validation path covers every source.
  const lyricsEntry = findEntry(entries, "lyrics.html");
  if (lyricsEntry) {
    const lyrics = new TextDecoder().decode(await extractEntry(bytes, view, lyricsEntry));
    const normalized = normalizeLyricsHtml(lyrics);
    if (normalized) manifest.lyricsHtml = normalized;
  }

  return manifest;
}

/** Read and validate a theme pack selected through an `<input type="file">`. */
export async function readThemePackFile(file: File): Promise<ThemeManifest> {
  if (file.size > MAX_PACK_BYTES) {
    throw new Error("theme pack is too large");
  }

  const name = file.name.toLowerCase();
  if (name.endsWith(".json")) {
    return parseThemeManifestJson(await file.text());
  }
  if (name.endsWith(".zip")) {
    return readZipPack(new Uint8Array(await file.arrayBuffer()));
  }
  throw new Error("theme packs must be .json or .zip files");
}
