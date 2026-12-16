<!-- Copyright 2026 Atemukesu | SPDX-License-Identifier: GPL-3.0-only -->
<script setup lang="ts">
import { useSmartTransitionStore } from "../stores/smartTransition";

const smart = useSmartTransitionStore();
</script>

<template>
  <div v-if="smart.cues.length" aria-hidden="true" class="pointer-events-none absolute inset-x-0 z-20">
    <span
      v-for="cue in smart.cues"
      :key="cue.kind"
      class="absolute size-1 -translate-x-1/2 -translate-y-1/2 rounded-full bg-accent ring-1 ring-surface"
      :style="{ left: `clamp(2px, ${cue.percent}%, calc(100% - 2px))` }"
    />
  </div>
</template>
