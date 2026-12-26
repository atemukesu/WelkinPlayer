<template>
  <svg viewBox="-200 -200 400 400" fill="none">
    <g stroke="currentColor" stroke-width="3.5">
      <ellipse v-for="i in 36" :key="i" rx="180" ry="82" :transform="`rotate(${i * 5}) translate(0 -14)`"/>
    </g>
    <path fill="#ff795d" d="M0-82 12-29 58-58 29-12 82 0 29 12 58 58 12 29 0 82-12 29-58 58-29 12-82 0-29-12-58-58-12-29Z"/>
    <circle r="15" fill="#dcff63"/>
  </svg>
</template>
