/**
 * Copyright 2026 Atemukesu
 * SPDX-License-Identifier: GPL-3.0-only
 */

import { createApp } from "vue";
import { createPinia } from "pinia";
import App from "./App.vue";
import { i18n } from "./i18n";
import "@fontsource-variable/noto-sans-sc";
import "./style.css";

createApp(App).use(createPinia()).use(i18n).mount("#app");

// Dev-only: resume a theme-pack hot-reload watcher left running before reload.
// Vite replaces `import.meta.env.DEV` with false in production, so this branch
// is dropped and the dev endpoint is never contacted by a shipped app.
if (import.meta.env.DEV) {
  void import("./lib/themeDev")
    .then(({ resumeThemeDev }) => resumeThemeDev())
    .catch((error) => console.warn("[welkin] theme hot reload failed to resume", error));
}
