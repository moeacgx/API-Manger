<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { RotateCcw, X } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  CARD_CHECK_ORDER,
  CARD_METRIC_ORDER,
  DEFAULT_CARD_CHECKS,
  DEFAULT_CARD_METRICS,
  type CardMetricKey,
  type CardPreferences,
} from '@/lib/quality-card'
import { checkKindLabel } from '@/lib/quality-format'
import type { CheckKind } from '@/api/quality'

// 列表设置：只勾选白名单里的测项与指标。
// - 保存后才写本账号的 localStorage；取消不改变。
// - 恢复默认只替换当前勾选，仍需保存。
// - 无账号（owner 为空）时只影响当前页面，不写浏览器存储。

const props = defineProps<{
  open: boolean
  preferences: CardPreferences
  owner: string | null
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  save: [preferences: CardPreferences]
}>()

const METRIC_LABELS: Record<CardMetricKey, string> = {
  requests: '请求数',
  last_seen: '最近记录',
}

const draftChecks = ref<CheckKind[]>([])
const draftMetrics = ref<CardMetricKey[]>([])

function resetDraft() {
  draftChecks.value = [...props.preferences.checks]
  draftMetrics.value = [...props.preferences.metrics]
}

watch(
  () => props.open,
  (open) => {
    if (open) resetDraft()
  },
  { immediate: true },
)

const persistable = computed(() => (props.owner ?? '').trim().length > 0)

function setCheck(kind: CheckKind, checked: boolean) {
  const next = new Set(draftChecks.value)
  if (checked) next.add(kind)
  else next.delete(kind)
  draftChecks.value = CARD_CHECK_ORDER.filter((entry) => next.has(entry))
}

function setMetric(metric: CardMetricKey, checked: boolean) {
  const next = new Set(draftMetrics.value)
  if (checked) next.add(metric)
  else next.delete(metric)
  draftMetrics.value = CARD_METRIC_ORDER.filter((entry) => next.has(entry))
}

function restoreDefaults() {
  draftChecks.value = [...DEFAULT_CARD_CHECKS]
  draftMetrics.value = [...DEFAULT_CARD_METRICS]
}

function save() {
  emit('save', { checks: [...draftChecks.value], metrics: [...draftMetrics.value] })
}

function close() {
  emit('update:open', false)
}
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent>
      <header class="flex shrink-0 items-start justify-between gap-4 border-b p-4">
        <div class="min-w-0">
          <DialogTitle>列表设置</DialogTitle>
          <DialogDescription class="mt-1">
            勾选模型卡片上显示的测项与指标。渠道、分组与模型始终可见；这里只改变本账号的浏览器显示。
          </DialogDescription>
        </div>
        <DialogClose as-child>
          <Button variant="ghost" size="sm">
            <X aria-hidden="true" />
            <span class="sr-only">关闭列表设置</span>
          </Button>
        </DialogClose>
      </header>

      <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
        <p
          v-if="!persistable"
          class="rounded-md border border-dashed bg-muted/30 px-3 py-2 text-xs text-muted-foreground"
          data-testid="settings-no-owner"
        >
          未识别当前账号：本次选择只影响当前页面，不会保存到浏览器。
        </p>

        <fieldset class="space-y-2">
          <legend class="text-sm font-semibold">测项</legend>
          <p class="text-[11px] text-muted-foreground">
            每个测项只按它自己的已完成/有效样本显示；没有证据时留“—”。
          </p>
          <div class="grid gap-1 sm:grid-cols-2">
            <label
              v-for="kind in CARD_CHECK_ORDER"
              :key="kind"
              class="flex min-h-9 items-center gap-2 rounded-md px-1.5 py-1 text-sm hover:bg-accent"
              :for="`card-check-${kind}`"
            >
              <Checkbox
                :id="`card-check-${kind}`"
                :model-value="draftChecks.includes(kind)"
                class="size-4"
                @update:model-value="setCheck(kind, $event === true)"
              />
              <span>{{ checkKindLabel(kind) }}</span>
            </label>
          </div>
        </fieldset>

        <fieldset class="space-y-2 border-t pt-3">
          <legend class="text-sm font-semibold">可选指标</legend>
          <div class="grid gap-1 sm:grid-cols-2">
            <label
              v-for="metric in CARD_METRIC_ORDER"
              :key="metric"
              class="flex min-h-9 items-center gap-2 rounded-md px-1.5 py-1 text-sm hover:bg-accent"
              :for="`card-metric-${metric}`"
            >
              <Checkbox
                :id="`card-metric-${metric}`"
                :model-value="draftMetrics.includes(metric)"
                class="size-4"
                @update:model-value="setMetric(metric, $event === true)"
              />
              <span>{{ METRIC_LABELS[metric] }}</span>
            </label>
          </div>
        </fieldset>

        <p class="rounded-md border border-dashed px-3 py-2 text-[11px] text-muted-foreground">
          保存后刷新仍按本账号恢复；取消不会修改已保存的设置。恢复默认会替换当前勾选，仍需点保存。
        </p>
      </div>

      <footer class="flex flex-wrap items-center justify-between gap-2 border-t p-4">
        <Button variant="ghost" size="sm" data-testid="settings-restore" @click="restoreDefaults">
          <RotateCcw aria-hidden="true" />
          恢复默认
        </Button>
        <div class="flex items-center gap-2">
          <Button variant="ghost" size="sm" data-testid="settings-cancel" @click="close">
            取消
          </Button>
          <Button size="sm" data-testid="settings-save" @click="save">保存</Button>
        </div>
      </footer>
    </DialogContent>
  </Dialog>
</template>
