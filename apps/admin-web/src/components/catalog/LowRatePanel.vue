<script setup lang="ts">
import { computed } from 'vue'
import type { Quote } from '@/api/catalog'
import { STABLE_RANKING_NOTICE, lowRateComparisons } from '@/lib/discovery-format'
import QuoteDisplay from './QuoteDisplay.vue'
import StatusBadge from './StatusBadge.vue'

// 低倍率只在同模型、币种与计费口径一致、报价可比且有效的线路之间比较。
// 没有来自下游的真实样本，不生成稳定性排行，也不拿离线夹具或主动试测拼凑。
export interface RateEntry {
  id: string
  model_key: string
  model_name: string
  group_name: string
  quote: Quote
}

const props = defineProps<{ lines: RateEntry[] }>()

const groups = computed(() => lowRateComparisons(props.lines))

function nameOf(modelKey: string): string {
  return props.lines.find((line) => line.model_key === modelKey)?.model_name ?? modelKey
}
</script>

<template>
  <section aria-labelledby="low-rate-title" class="space-y-3">
    <div>
      <h3 id="low-rate-title" class="text-sm font-semibold text-foreground">同模型低倍率对比</h3>
      <p class="mt-0.5 text-xs text-muted-foreground">
        只比较本站点内同模型、币种与计费口径一致、报价可比的线路；待核对、过期或无可比口径的线路不参与。
      </p>
    </div>

    <p v-if="groups.length === 0" class="text-sm text-muted-foreground">
      没有可以互相比较的同模型线路：需要至少两条口径一致且报价可比的线路。
    </p>

    <div v-for="group in groups" :key="`${group.modelKey}:${group.basis}`">
      <p class="flex flex-wrap items-baseline gap-x-2 text-sm font-medium text-foreground">
        {{ nameOf(group.modelKey) }}
        <code class="text-xs font-normal text-muted-foreground">{{ group.modelKey }}</code>
        <span class="text-xs font-normal text-muted-foreground">{{ group.basis }}</span>
      </p>
      <ol class="mt-1 divide-y border-y">
        <li v-for="(line, index) in group.lines" :key="line.id" class="flex flex-wrap items-center gap-3 py-2">
          <div class="w-24 shrink-0"><QuoteDisplay :quote="line.quote" compact /></div>
          <p class="min-w-0 flex-1 text-sm break-words text-foreground">{{ line.group_name }}</p>
          <StatusBadge v-if="index === 0" tone="success">最低</StatusBadge>
        </li>
      </ol>
    </div>

    <p class="text-xs text-muted-foreground">{{ STABLE_RANKING_NOTICE }}</p>
  </section>
</template>
