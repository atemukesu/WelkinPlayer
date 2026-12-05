/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

/**
 * Developer-mode switch.
 *
 * Developer tools only make sense in a dev build, so the switch is hidden in
 * production and the pref simply stays false there. The value is kept locally;
 * it is never synced with the profile.
 */

import { ref, watch } from "vue";

const STORAGE_KEY = "welkin-developer-mode";

/** Whether developer tools may be shown. Always false in production. */
export const developerModeAvailable = import.meta.env.DEV;

function readStored(): boolean {
  if (!developerModeAvailable) return false;
  try {
    return localStorage.getItem(STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

export const developerMode = ref(readStored());

watch(developerMode, (enabled) => {
  try {
    localStorage.setItem(STORAGE_KEY, enabled ? "1" : "0");
  } catch {
    // Storage can be unavailable; the switch still works for this session.
  }
});

export function setDeveloperMode(enabled: boolean) {
  developerMode.value = enabled;
}
