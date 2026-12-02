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

const selectClass =
  'min-h-11 w-full rounded-md border border-input bg-card px-3 py-2 text-sm text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60'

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
  <div class="rounded-lg border bg-card p-3">
    <p class="text-xs text-muted-foreground">
      筛选由服务端执行。这里的筛选和规则页的分组折叠只改变显示范围，不改变执行范围。
    </p>
    <div class="mt-2 grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
      <div class="grid gap-1">
        <label for="queue-rule" class="text-xs font-medium text-muted-foreground">规则</label>
        <select
          id="queue-rule"
          :class="selectClass"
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

      <div class="grid gap-1">
        <label for="queue-site" class="text-xs font-medium text-muted-foreground">站点</label>
        <select
          id="queue-site"
          :class="selectClass"
          :disabled="disabled"
          :value="siteId ?? ''"
          @change="onSite"
        >
          <option value="">全部站点</option>
          <option v-for="site in sites" :key="site.id" :value="site.id">{{ site.name }}</option>
        </select>
      </div>

      <div class="grid gap-1">
        <label for="queue-status" class="text-xs font-medium text-muted-foreground">状态</label>
        <select
          id="queue-status"
          :class="selectClass"
          :disabled="disabled"
          :value="status"
          @change="onStatus"
        >
          <option v-for="option in JOB_STATUS_FILTERS" :key="option.value" :value="option.value">
            {{ option.label }}
          </option>
        </select>
      </div>

      <div class="grid gap-1">
        <label for="queue-source" class="text-xs font-medium text-muted-foreground">来源</label>
        <select
          id="queue-source"
          :class="selectClass"
          :disabled="disabled"
          :value="source"
          @change="onSource"
        >
          <option value="all">全部来源</option>
          <option value="rule">规则入队</option>
          <option value="manual">目录手动选模</option>
        </select>
      </div>

      <div class="flex items-end sm:col-span-2 lg:col-span-4">
        <Button
          variant="ghost"
          :disabled="disabled || (!ruleId && !siteId && status === 'all' && source === 'all')"
          @click="emit('clear')"
        >
          <RotateCcw aria-hidden="true" />
          清除筛选
        </Button>
      </div>
    </div>
  </div>
</template>
