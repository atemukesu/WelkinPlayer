/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

import type { Component } from "vue";
import { CircleCheck, Disc3, HardDrive, HardDriveDownload, Heart, LayoutGrid, Library, ListMusic, Mic2, Settings2 } from "@lucide/vue";

export type View = "library" | "tracks" | "favorites" | "stats" | "annual" | "categories" | "artists" | "albums" | "sources" | "source-browser" | "source-config" | "playlists" | "playlist-new" | "lyrics-edit" | "track-edit" | "track-info" | "downloading" | "downloaded" | "settings" | "themes" | "sponsor" | "player";

// The appearance model lives in `lib/theme.ts`; re-export it here so existing
// navigation/settings imports keep working.
export { accents } from "./theme";
export type { Accent, Theme } from "./theme";

export interface NavItem {
  id: View;
  labelKey: string;
  index: string;
  icon: Component;
}

export const navItems: NavItem[] = [
  { id: "library", labelKey: "nav.library", index: "01", icon: Library },
];

/** Settings entry, pinned to the bottom of the navigation. */
export const settingsNavItem: NavItem = { id: "settings", labelKey: "nav.settings", index: "02", icon: Settings2 };

/** Collections shown in a dedicated sidebar group, below the primary nav. */
export const collectionNavItems: NavItem[] = [
  { id: "favorites", labelKey: "nav.favorites", index: "F", icon: Heart },
  { id: "tracks", labelKey: "nav.tracks", index: "A", icon: ListMusic },
];

/** Wide-screen hub that leads to every library classification. */
export const categoriesNavItem: NavItem = { id: "categories", labelKey: "nav.categories", index: "G", icon: LayoutGrid };

/** Library classifications, grouped with the collections in the navigation. */
export const classificationNavItems: NavItem[] = [
  { id: "artists", labelKey: "nav.artists", index: "G", icon: Mic2 },
  { id: "albums", labelKey: "nav.albums", index: "B", icon: Disc3 },
  { id: "sources", labelKey: "nav.sources", index: "S", icon: HardDrive },
];

/** Manual cache download manager, grouped with the library entries. */
export const downloadNavItems: NavItem[] = [
  { id: "downloading", labelKey: "nav.downloading", index: "D", icon: HardDriveDownload },
  { id: "downloaded", labelKey: "nav.downloaded", index: "C", icon: CircleCheck },
];
