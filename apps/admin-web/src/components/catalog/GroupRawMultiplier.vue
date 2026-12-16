<script setup lang="ts">
import { computed } from 'vue'
import type { GroupInfo, GroupRawSource } from '@/api/catalog'
import { formatMultiplier, groupRawSourceKey } from '@/lib/catalog-format'

const props = defineProps<{ group: GroupInfo; sources: GroupRawSource[] }>()
const sourceNumber = computed(() => {
  const source = props.group.raw_source
  return source ? props.sources.findIndex(item => groupRawSourceKey(item) === groupRawSourceKey(source)) + 1 : 0
})
</script>

<template>
  <p class="mt-1 flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-[11px]">
    <span class="font-medium tabular-nums text-foreground">原始倍率 {{ formatMultiplier(group.raw_multiplier) ?? '未知' }}</span>
    <span v-if="group.raw_source && sourceNumber" class="text-muted-foreground">来源 {{ sourceNumber }} · 原组 {{ group.raw_source.upstream_key }}</span>
    <span v-if="!group.lines.length" class="text-muted-foreground">尚未关联模型 · 暂无核验报价</span>
  </p>
</template>
