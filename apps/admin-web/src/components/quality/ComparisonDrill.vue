<script setup lang="ts">
import { computed } from 'vue'
import { Layers, LoaderCircle, Pencil, TriangleAlert, X } from '@lucide/vue'
import { isValidSiteId } from '@/api/quality'
import type {
  ChannelComparison,
  ComparisonChannel,
  ComparisonEvidenceItem,
  ComparisonGroup,
} from '@/api/quality-comparison'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { formatTimestamp } from '@/lib/catalog-format'
import { describeComparisonError } from '@/lib/quality-comparison-error'
import {
  COMPARISON_METRICS,
  formatMetric,
  lowSampleNote,
  metricSupport,
  setAsideNotes,
  type ComparisonMetricKey,
} from '@/lib/quality-comparison'
import { isQualityRetryable } from '@/lib/quality-error'
import { checkKindLabel, describeReason, formatInt, outcomeCopy, sourceCopy } from '@/lib/quality-format'
import { formatTokensPerSecond, MODE_LABELS, rateValue } from '@/lib/quality-speed'
import OutputSpeedSummary from './OutputSpeedSummary.vue'

// 下钻：所选渠道/日期下的精确分组与逐轮证据。
// - 分组汇总来自服务端，覆盖本次选择下的全部可比证据；逐轮明细是分页的，
//   已加载的行数可以少于汇总轮数，界面写明“已加载 x / 共 y”，分页不改变任何汇总分母。
// - 逐轮的结果是所选测项自己的结果；整轮详情用既有证据抽屉查看。
// - 只有精确的渠道 ID 与分组 ID 才提供渠道入口；未知归属、未确认分组没有任何入口，不按名称猜测。

const props = defineProps<{
  data: ChannelComparison
  channels: ComparisonChannel[]
  evidence: ComparisonEvidenceItem[]
  metric: ComparisonMetricKey
  canEditChannel?: boolean
  /** 正在读取新的选择（旧选择的内容已隐藏）。 */
  loading?: boolean
  loadingMore?: boolean
  /** 读取所选范围失败（旧选择的内容已隐藏）。 */
  error?: unknown
  /** 加载更多失败：已加载的内容保留。 */
  moreError?: unknown
  drift?: string | null
}>()

const emit = defineEmits<{
  clear: []
  'load-more': []
  retry: []
  'open-evidence': [item: ComparisonEvidenceItem]
  'open-channel': [payload: { siteId: string; intent: 'groups' | 'edit' }]
}>()

const channelById = computed(() => {
  const map = new Map<string, ComparisonChannel>()
  for (const channel of props.channels) {
    if (channel.channel_id !== null) map.set(channel.channel_id, channel)
  }
  return map
})

function channelName(id: string | null): string {
  if (id === null) return '未知归属'
  return channelById.value.get(id)?.channel_name ?? id
}

const selection = computed(() => props.data.selection)

const selectionText = computed(() => {
  const picked = selection.value
  const channel = picked.unknown_channel
    ? '未知归属'
    : picked.channel_id !== null
      ? channelName(picked.channel_id)
      : '全部渠道'
  return { channel, date: picked.date ?? '整个窗口' }
})

const source = computed(() => sourceCopy(props.data.scope.source))

function groupKey(group: { channel_id: string | null; group_id: string | null }): string {
  return `${group.channel_id ?? '∅'}\u001f${group.group_id ?? '∅'}`
}

function itemsOf(group: ComparisonGroup): ComparisonEvidenceItem[] {
  const key = groupKey(group)
  return props.evidence.filter((item) => groupKey(item) === key)
}

function groupTitle(group: ComparisonGroup): string {
  return group.group_name ?? group.group_id ?? '未确认分组'
}

/** 精确渠道 ID 与分组 ID 同时存在才有入口。 */
function canOpen(group: ComparisonGroup): boolean {
  return group.group_id !== null && isValidSiteId(group.channel_id)
}

function open(group: ComparisonGroup, intent: 'groups' | 'edit') {
  if (!canOpen(group) || !isValidSiteId(group.channel_id)) return
  emit('open-channel', { siteId: group.channel_id, intent })
}

const loadedNote = computed(() => {
  const page = props.data.evidence
  return `已加载 ${formatInt(props.evidence.length)} / 共 ${formatInt(page.total)} 轮逐轮证据`
})

/** 逐轮行的测速摘要：只取该轮自身汇总里有有效样本的整次平均，按口径分列。 */
function roundSpeedText(item: ComparisonEvidenceItem): string | null {
  const speed = item.summary.output_speed
  if (!speed) return null
  const parts = speed.buckets.flatMap((bucket) => {
    const value = rateValue(bucket.request)
    return value === null ? [] : [`${MODE_LABELS[bucket.mode]} ${formatTokensPerSecond(value)}`]
  })
  return parts.length > 0 ? parts.join('，') : null
}

const errorCopy = computed(() => describeComparisonError(props.error))
const moreErrorCopy = computed(() => describeComparisonError(props.moreError))
</script>

<template>
  <section
    aria-labelledby="comparison-drill-heading"
    class="rounded-lg border border-primary/25 bg-card"
    data-testid="comparison-drill"
  >
    <header class="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-2">
      <div class="min-w-0">
        <h3 id="comparison-drill-heading" class="text-sm font-semibold">分组证据</h3>
        <p class="mt-0.5 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-[11px] text-muted-foreground">
          <span data-testid="drill-channel">{{ selectionText.channel }}</span>
          <span aria-hidden="true">·</span>
          <span class="font-mono tabular-nums" data-testid="drill-date">{{ selectionText.date }}</span>
          <span aria-hidden="true">·</span>
          <span class="font-mono break-all">{{ data.scope.model }}</span>
          <span aria-hidden="true">·</span>
          <span>{{ checkKindLabel(data.scope.check_kind) }}</span>
          <Badge :variant="source.tone" class="px-1.5 py-0 text-[11px]">
            <component :is="source.icon" aria-hidden="true" />
            {{ source.text }}
          </Badge>
        </p>
      </div>
      <Button variant="outline" size="sm" class="min-h-8" data-testid="clear-selection" @click="emit('clear')">
        <X aria-hidden="true" />
        清除选择
      </Button>
    </header>

    <div class="space-y-2 px-3 py-2" aria-live="polite">
      <p v-if="loading" role="status" class="flex items-center gap-2 text-xs text-muted-foreground">
        <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取所选范围的分组与逐轮证据…
      </p>

      <Alert v-else-if="error" variant="destructive">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ errorCopy.title }}</AlertTitle>
          <AlertDescription>
            {{ errorCopy.detail }}
            <div v-if="isQualityRetryable(error)" class="mt-2">
              <Button variant="outline" size="sm" @click="emit('retry')">重试</Button>
            </div>
          </AlertDescription>
        </div>
      </Alert>

      <template v-else>
        <p
          v-if="data.groups.length === 0"
          class="rounded-md border border-dashed px-3 py-4 text-center text-xs text-muted-foreground"
          data-testid="drill-empty"
        >
          所选范围内没有可比的分组证据。这表示没有记录，不等于通过或零样本。
        </p>

        <article
          v-for="group in data.groups"
          :key="groupKey(group)"
          class="rounded-md border px-3 py-2"
          data-testid="drill-group"
          :data-group="group.group_id ?? 'unknown'"
        >
          <div class="flex flex-wrap items-start justify-between gap-2">
            <div class="min-w-0">
              <p class="text-sm font-semibold break-all" data-testid="group-title">{{ groupTitle(group) }}</p>
              <p class="text-[11px] text-muted-foreground">
                {{ channelName(group.channel_id) }}
                <template v-if="group.group_id !== null && group.group_name !== null">
                  · <span class="font-mono break-all">{{ group.group_id }}</span>
                </template>
                <template v-if="group.group_id === null"> · 目录无法精确确认分组，没有渠道入口</template>
                <template v-else-if="group.channel_id === null"> · 归属未知，没有渠道入口</template>
              </p>
            </div>
            <div v-if="canOpen(group)" class="flex shrink-0 items-center gap-1">
              <Button variant="outline" size="sm" class="min-h-8" data-testid="open-channel-groups" @click="open(group, 'groups')">
                <Layers aria-hidden="true" />
                查看渠道分组
              </Button>
              <Button
                v-if="canEditChannel"
                variant="outline"
                size="sm"
                class="min-h-8"
                data-testid="open-channel-edit"
                @click="open(group, 'edit')"
              >
                <Pencil aria-hidden="true" />
                编辑渠道
              </Button>
            </div>
          </div>

          <dl class="mt-2 grid gap-2 sm:grid-cols-3">
            <div v-for="entry in COMPARISON_METRICS" :key="entry.key" class="rounded-md bg-muted/50 px-2 py-1.5" :data-metric="entry.key">
              <dt class="text-[11px] text-muted-foreground">{{ entry.label }}</dt>
              <dd class="font-mono text-sm font-semibold tabular-nums" :class="entry.key === metric ? 'text-primary' : ''">
                {{ formatMetric(group.summary, entry.key) }}
              </dd>
              <dd class="text-[11px] text-muted-foreground">
                {{ metricSupport(group.summary, entry.key) }}
                <template v-if="lowSampleNote(group.summary, entry.key, data.thresholds)">
                  · {{ lowSampleNote(group.summary, entry.key, data.thresholds) }}
                </template>
              </dd>
            </div>
          </dl>
          <p v-if="setAsideNotes(group.summary).length > 0" class="mt-1 text-[11px] text-muted-foreground">
            另有 {{ setAsideNotes(group.summary).join('、') }}，不计入通过率分母。
          </p>
          <div v-if="group.summary.output_speed !== undefined" class="mt-2" data-testid="group-speed">
            <OutputSpeedSummary :speed="group.summary.output_speed" scope-label="该分组全范围" />
          </div>

          <details v-if="itemsOf(group).length > 0" class="mt-2 border-t pt-1.5" data-testid="group-rounds">
            <summary class="cursor-pointer rounded text-xs text-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
              查看逐轮证据（已加载 {{ itemsOf(group).length }} / 共 {{ group.summary.rounds }} 轮）
            </summary>
            <ol class="mt-1 divide-y text-xs">
              <li v-for="item in itemsOf(group)" :key="item.id" class="flex flex-wrap items-center gap-x-2 gap-y-1 py-1.5" data-testid="round-row">
                <time class="font-mono tabular-nums" :datetime="item.recorded_at">{{ formatTimestamp(item.recorded_at) }}</time>
                <span class="tabular-nums">第 {{ item.round }} 轮</span>
                <Badge :variant="outcomeCopy(item.outcome).tone" class="px-1.5 py-0 text-[11px]">
                  <component :is="outcomeCopy(item.outcome).icon" aria-hidden="true" />
                  {{ outcomeCopy(item.outcome).text }}
                </Badge>
                <span class="text-muted-foreground">{{ describeReason(item.reason).title }}</span>
                <span class="text-muted-foreground tabular-nums">
                  尝试 {{ item.summary.attempted_samples === null ? '—' : formatInt(item.summary.attempted_samples) }} 次
                  <template v-if="item.summary.timed_success_samples > 0"> · {{ item.summary.timed_success_samples }} 个计时成功样本</template>
                </span>
                <span v-if="roundSpeedText(item)" class="text-muted-foreground tabular-nums" data-testid="round-speed">
                  {{ roundSpeedText(item) }}
                </span>
                <Button variant="ghost" size="sm" class="ml-auto min-h-8" @click="emit('open-evidence', item)">
                  查看证据
                </Button>
              </li>
            </ol>
          </details>
          <p v-else-if="group.summary.rounds > 0" class="mt-2 border-t pt-1.5 text-[11px] text-muted-foreground">
            这个分组的逐轮证据还没有加载到；加载更多后会出现在这里。
          </p>
        </article>

        <div v-if="data.groups.length > 0" class="flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-muted-foreground">
          <span class="tabular-nums" data-testid="evidence-loaded">{{ loadedNote }}</span>
          <Button
            v-if="data.evidence.has_more"
            variant="outline"
            size="sm"
            class="min-h-8"
            :disabled="loadingMore"
            data-testid="load-more-evidence"
            @click="emit('load-more')"
          >
            {{ loadingMore ? '加载中…' : '加载更多逐轮证据' }}
          </Button>
          <span>逐轮证据分页只影响明细列表，不改变上面的排行、趋势与分组汇总分母。</span>
        </div>
        <Alert v-if="data.groups.length > 0 && moreError" variant="destructive" data-testid="more-error">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ moreErrorCopy.title }}</AlertTitle>
            <AlertDescription>
              已显示此前加载的内容。{{ moreErrorCopy.detail }}
              <div v-if="isQualityRetryable(moreError)" class="mt-2">
                <Button variant="outline" size="sm" @click="emit('load-more')">重试加载更多</Button>
              </div>
            </AlertDescription>
          </div>
        </Alert>
        <p v-if="drift" class="rounded-md border border-dashed border-warning/40 bg-warning-soft/40 px-2 py-1.5 text-[11px] text-warning" data-testid="drift-note">
          {{ drift }}
        </p>
      </template>
    </div>
  </section>
</template>
