/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

// A one-off release, bounded by local midnights on the user's device.
export function annualAvailable(now = new Date()) {
  return now >= new Date(2026, 11, 17) && now < new Date(2027, 0, 17);
}
