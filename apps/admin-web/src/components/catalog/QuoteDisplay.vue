<script setup lang="ts">
import { computed } from 'vue'
import { TriangleAlert } from '@lucide/vue'
import type { Quote } from '@/api/catalog'
import { formatNominal, formatPriceBasis, quotePrimary } from '@/lib/catalog-format'

// 折算倍率优先、最醒目；标称倍率与币种/计费口径其次；
// 缺项显示“待核对”，不以 0 或默认充值比例顶替。
const props = defineProps<{
  quote: Quote
  /** 表格内使用的紧凑字号；详情里用默认字号。 */
  compact?: boolean
}>()

const primary = computed(() => quotePrimary(props.quote))
const nominal = computed(() => formatNominal(props.quote))
const basis = computed(() => formatPriceBasis(props.quote))
</script>

<template>
  <div class="space-y-1">
    <p
      v-if="primary.value"
      class="font-semibold tracking-tight text-foreground tabular-nums"
      :class="compact ? 'text-lg' : 'text-xl'"
    >
      {{ primary.value }}
      <span class="sr-only">折算倍率</span>
    </p>
    <p v-else class="flex items-start gap-1.5 text-sm font-medium text-warning">
      <TriangleAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
      <span>{{ primary.gap }}</span>
    </p>
    <p v-if="nominal || basis" class="text-xs leading-relaxed text-muted-foreground">
      <span v-if="nominal">{{ nominal }}</span>
      <span v-if="nominal && basis"> · </span>
      <span v-if="basis">{{ basis }}</span>
    </p>
    <p v-else-if="primary.value" class="text-xs text-muted-foreground">币种或计费口径待核对</p>
  </div>
</template>
