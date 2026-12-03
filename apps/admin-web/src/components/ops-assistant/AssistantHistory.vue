<script setup lang="ts">
import { computed } from 'vue'
import type { OperationHistoryView } from '@/api/consultation-contract'
import { Badge } from '@/components/ui/badge'
import { HISTORY_COPY, formatMicros } from './format'

// 目录试测命令审计（排队/取消）的五种状态分别呈现；不是下游操作历史，也不是完整作业生命周期。
// 未获准与不可用没有窗口和事件，必须与“窗口内无匹配记录”区分显示，不能当作空历史。

const props = defineProps<{ history: OperationHistoryView }>()
const copy = computed(() => HISTORY_COPY[props.history.status])
</script>

<template>
  <section class="space-y-2 rounded-md border p-3" aria-label="目录试测操作历史" data-testid="assistant-history" :data-status="history.status">
    <div class="flex flex-wrap items-center gap-2">
      <h3 class="text-sm font-medium">目录试测操作历史</h3>
      <Badge :variant="copy.tone">{{ copy.label }}</Badge>
    </div>
    <p class="text-xs leading-relaxed text-muted-foreground">{{ copy.detail }}</p>
    <p v-if="history.window" class="text-xs text-muted-foreground">
      窗口 {{ formatMicros(history.window.startUs) }} – {{ formatMicros(history.window.endUs) }}
    </p>
    <ul v-if="history.events.length > 0" class="space-y-1" aria-label="命令记录">
      <li v-for="event in history.events" :key="event.reference" class="min-w-0 text-xs" data-testid="assistant-history-event">
        <span class="font-medium">{{ event.action === 'enqueue' ? '排队命令已接受' : '取消命令' }}</span>
        <span class="text-muted-foreground"> · {{ formatMicros(event.occurredAtUs) }}</span>
        <span class="block font-mono break-all text-muted-foreground">{{ event.reference }}</span>
      </li>
    </ul>
    <p class="text-xs text-muted-foreground">下游业务操作历史尚未接入，不能由此推断。</p>
  </section>
</template>
