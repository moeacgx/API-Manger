<script setup lang="ts">
// 登录页的装饰图：一个入口分出多条模型线路，经过渠道节点到达各自的模型端点。
// 纯示意，不含任何真实数据；颜色只引用语义变量。
const rows = [60, 120, 180, 240, 300]
const featured = 120
</script>

<template>
  <svg
    viewBox="0 0 480 360"
    class="h-auto w-full max-w-lg"
    fill="none"
    aria-hidden="true"
    focusable="false"
  >
    <g stroke-width="2" stroke-linecap="round">
      <template v-for="y in rows" :key="y">
        <path
          :d="`M44 180 H92 C124 180 116 ${y} 148 ${y} H340`"
          :class="y === featured ? 'stroke-primary' : 'stroke-primary/30'"
        />
        <path
          v-if="y === featured"
          :d="`M44 180 H92 C124 180 116 ${y} 148 ${y} H340`"
          class="route-flow stroke-card"
        />
        <circle
          cx="236"
          :cy="y"
          r="7"
          :class="y === featured ? 'fill-primary stroke-primary' : 'fill-card stroke-primary/50'"
        />
        <rect
          x="340"
          :y="y - 17"
          width="96"
          height="34"
          rx="8"
          :class="y === featured ? 'fill-accent stroke-primary' : 'fill-card stroke-primary/30'"
        />
        <rect
          x="354"
          :y="y - 3"
          :width="y === featured ? 56 : 30 + ((y / 60) % 3) * 12"
          height="6"
          rx="3"
          :class="y === featured ? 'fill-primary stroke-none' : 'fill-primary/30 stroke-none'"
        />
      </template>
    </g>
    <circle cx="44" cy="180" r="12" class="fill-primary stroke-none" />
    <circle cx="44" cy="180" r="22" class="stroke-primary/40" stroke-width="2" />
  </svg>
</template>
