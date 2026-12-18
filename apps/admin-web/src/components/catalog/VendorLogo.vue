<script lang="ts">
// 从公开图标包生成同源资源索引，按厂商键或名称查找，优先使用彩色图标。
const assets = import.meta.glob<string>([
  '/node_modules/@lobehub/icons-static-png/light/*.png',
  '!/node_modules/@lobehub/icons-static-png/light/*-text*.png',
  '!/node_modules/@lobehub/icons-static-png/light/*-brand*.png',
], { exhaustive: true, query: '?url&no-inline', import: 'default' })

function normalize(value: string) {
  return value.normalize('NFKC').trim().toLowerCase().replace(/^vendor:/, '').replace(/[\s._-]+/g, '')
}

const icons = new Map<string, () => Promise<string>>()
for (const [path, load] of Object.entries(assets)) {
  const file = path.slice(path.lastIndexOf('/') + 1, -4)
  const key = normalize(file.replace(/-color$/, ''))
  if (file.endsWith('-color') || !icons.has(key)) icons.set(key, load)
}
</script>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Building2 } from '@lucide/vue'

const props = defineProps<{ vendorKey: string; name: string }>()
const loadIcon = computed(() => icons.get(normalize(props.vendorKey)) ?? icons.get(normalize(props.name)))
const src = ref<string>()

watch(loadIcon, async (load, _, cleanup) => {
  src.value = undefined
  if (!load) return
  let current = true
  cleanup(() => { current = false })
  const url = await load().catch(() => undefined)
  if (current) src.value = url
}, { immediate: true })
</script>

<template>
  <span v-if="vendorKey && !['all', 'unknown', 'mixed'].includes(vendorKey)" aria-hidden="true"
    class="inline-flex size-5 shrink-0 items-center justify-center rounded-md bg-white p-0.5">
    <img v-if="src" :key="src" :src="src" alt="" class="size-4 object-contain" decoding="async" @error="src = undefined" />
    <Building2 v-else class="size-4 text-slate-500" />
  </span>
</template>
