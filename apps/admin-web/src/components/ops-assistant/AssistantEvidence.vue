<script setup lang="ts">
import { Info } from '@lucide/vue'
import type { Consultation } from '@/api/consultation-contract'
import { Badge } from '@/components/ui/badge'
import {
  FLAG_COPY,
  PREVIEW_COPY,
  SOURCE_LABEL,
  SUMMARY_LABEL,
  SUMMARY_TONE,
  UNAVAILABLE_COPY,
  formatSeconds,
} from './format'

// 证据只渲染固定文本与结构化字段：稳定引用、来源、时间窗、样本数与固定结论；
// 低覆盖、矛盾、过时、来源未接入分别说明；建议预览在当前合同恒为空，只显示服务端给出的原因。

defineProps<{ result: Consultation }>()
</script>

<template>
  <div class="space-y-3" data-testid="assistant-evidence">
    <ul v-if="result.flags.length > 0" class="space-y-1" aria-label="需要注意的证据状态" data-testid="assistant-flags">
      <li v-for="flag in result.flags" :key="flag" class="flex flex-wrap items-start gap-2 text-xs" :data-flag="flag">
        <Badge variant="warning">{{ FLAG_COPY[flag].label }}</Badge>
        <span class="min-w-0 flex-1 leading-relaxed text-muted-foreground">{{ FLAG_COPY[flag].detail }}</span>
      </li>
    </ul>

    <p v-if="result.evidence.length === 0" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-testid="assistant-evidence-empty">
      没有可显示的证据；这不代表一切正常。
    </p>
    <ul v-else class="grid gap-2 sm:grid-cols-2" aria-label="证据">
      <li v-for="item in result.evidence" :key="item.id" class="min-w-0 space-y-1.5 rounded-md border p-3" data-testid="assistant-evidence-item">
        <div class="flex flex-wrap items-center gap-1.5">
          <span class="text-sm font-medium">{{ SOURCE_LABEL[item.source] }}</span>
          <Badge :variant="SUMMARY_TONE[item.summary]">{{ SUMMARY_LABEL[item.summary] }}</Badge>
        </div>
        <p class="font-mono text-xs break-all text-muted-foreground">引用 {{ item.id }} · 版本 {{ item.version }}</p>
        <p class="text-xs text-muted-foreground">
          时间窗
          <template v-if="item.window">{{ formatSeconds(item.window.start) }} – {{ formatSeconds(item.window.end) }}</template>
          <template v-else>未记录</template>
        </p>
        <p class="text-xs text-muted-foreground">
          样本数 {{ item.coverage === null ? '未记录' : item.coverage }} ·
          观察时间 {{ item.observedAt === null ? '未记录' : formatSeconds(item.observedAt) }}
        </p>
      </li>
    </ul>

    <p class="flex items-start gap-2 text-xs leading-relaxed text-muted-foreground" data-testid="assistant-unavailable">
      <Info class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
      {{ UNAVAILABLE_COPY }}
    </p>

    <div class="rounded-md border border-dashed p-3 text-xs leading-relaxed text-muted-foreground" data-testid="assistant-preview">
      <p class="font-medium text-foreground">建议预览：未提供</p>
      <p class="mt-1">{{ PREVIEW_COPY[result.previewReason] }}本页没有写入、审批或回退操作。</p>
    </div>
  </div>
</template>
