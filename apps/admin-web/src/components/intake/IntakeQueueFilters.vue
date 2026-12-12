<script setup lang="ts">
import { RotateCcw } from '@lucide/vue'
import type { IntakeRule, JobSource, JobStatus } from '@/api/intake'
import { Button } from '@/components/ui/button'
import { JOB_STATUS_FILTERS } from '@/lib/intake-format'

// 队列筛选：规则、站点、状态、来源都由服务端过滤，改变筛选不会改变规则匹配或执行范围。
const props = defineProps<{
  rules: IntakeRule[]
  sites: { id: string; name: string }[]
  ruleId: string | null
  siteId: string | null
  status: JobStatus | 'all'
  source: JobSource | 'all'
  disabled?: boolean
}>()

const emit = defineEmits<{
  rule: [id: string | null]
  site: [id: string | null]
  status: [value: JobStatus | 'all']
  source: [value: JobSource | 'all']
  clear: []
}>()

function onRule(event: Event) {
  emit('rule', (event.target as HTMLSelectElement).value || null)
}

function onSite(event: Event) {
  emit('site', (event.target as HTMLSelectElement).value || null)
}

function onStatus(event: Event) {
  emit('status', (event.target as HTMLSelectElement).value as JobStatus | 'all')
}

function onSource(event: Event) {
  emit('source', (event.target as HTMLSelectElement).value as JobSource | 'all')
}
</script>

<template>
  <div class="flex flex-wrap items-end gap-2 rounded-lg border bg-card px-3 py-2.5">
    <div class="flex items-center gap-1.5">
      <label for="queue-rule" class="text-[10px] text-muted-foreground">规则</label>
      <select
        id="queue-rule"
        class="h-8 rounded-md border border-input bg-card px-2 text-xs text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60"
        :disabled="disabled"
        :value="ruleId ?? ''"
        @change="onRule"
      >
        <option value="">全部规则</option>
        <option v-for="rule in rules" :key="rule.id" :value="rule.id">
          {{ rule.name }} · v{{ rule.version }}{{ rule.enabled ? '' : '（停用）' }}
        </option>
      </select>
    </div>

    <div class="flex items-center gap-1.5">
      <label for="queue-site" class="text-[10px] text-muted-foreground">站点</label>
      <select
        id="queue-site"
        class="h-8 rounded-md border border-input bg-card px-2 text-xs text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60"
        :disabled="disabled"
        :value="siteId ?? ''"
        @change="onSite"
      >
        <option value="">全部站点</option>
        <option v-for="site in sites" :key="site.id" :value="site.id">{{ site.name }}</option>
      </select>
    </div>

    <div class="flex items-center gap-1.5">
      <label for="queue-status" class="text-[10px] text-muted-foreground">状态</label>
      <select
        id="queue-status"
        class="h-8 rounded-md border border-input bg-card px-2 text-xs text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60"
        :disabled="disabled"
        :value="status"
        @change="onStatus"
      >
        <option v-for="option in JOB_STATUS_FILTERS" :key="option.value" :value="option.value">
          {{ option.label }}
        </option>
      </select>
    </div>

    <div class="flex items-center gap-1.5">
      <label for="queue-source" class="text-[10px] text-muted-foreground">来源</label>
      <select
        id="queue-source"
        class="h-8 rounded-md border border-input bg-card px-2 text-xs text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60"
        :disabled="disabled"
        :value="source"
        @change="onSource"
      >
        <option value="all">全部来源</option>
        <option value="rule">规则入队</option>
        <option value="manual">目录手动选模</option>
      </select>
    </div>

    <Button
      variant="ghost"
      size="sm"
      class="ml-auto"
      :disabled="disabled || (!ruleId && !siteId && status === 'all' && source === 'all')"
      @click="emit('clear')"
    >
      <RotateCcw aria-hidden="true" />
      清除筛选
    </Button>
  </div>
</template>
