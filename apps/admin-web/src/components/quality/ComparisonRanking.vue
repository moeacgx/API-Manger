<script setup lang="ts">
import { computed } from 'vue'
import type {
  ComparisonChannel,
  ComparisonRanking,
  ComparisonThresholds,
} from '@/api/quality-comparison'
import {
  formatMetric,
  lowSampleNote,
  metricDescriptor,
  metricState,
  metricSupport,
  metricValue,
  setAsideNotes,
  type ComparisonMetricKey,
} from '@/lib/quality-comparison'
import SeriesMark from './SeriesMark.vue'

// 区间排行：条形图（可访问的按钮列表）。顺序完全来自服务端 ranking；
// 未知归属、低样本、缺测不参加排行，单列在下方并说明原因。
// 条长只表示该指标的相对大小；真实 0 保留，缺测不画条。

const props = defineProps<{
  channels: ComparisonChannel[]
  ranking: ComparisonRanking
  metric: ComparisonMetricKey
  thresholds: ComparisonThresholds
  selectedChannelId: string | null
  unknownSelected: boolean
  /** 渠道 ID → 系列序号；与趋势图共用，保证颜色与形状一致。 */
  seriesIndex: (id: string | null) => number
  busy?: boolean
}>()

const emit = defineEmits<{
  'select-channel': [id: string]
  'select-unknown': []
}>()

const descriptor = computed(() => metricDescriptor(props.metric))

const byId = computed(() => {
  const map = new Map<string, ComparisonChannel>()
  for (const channel of props.channels) {
    if (channel.channel_id !== null) map.set(channel.channel_id, channel)
  }
  return map
})

const ranked = computed(() =>
  props.ranking[props.metric].flatMap((id) => {
    const channel = byId.value.get(id)
    return channel ? [channel] : []
  }),
)

const unranked = computed(() => {
  const rankedIds = new Set(props.ranking[props.metric])
  const rest = props.channels.filter((channel) => channel.channel_id === null || !rankedIds.has(channel.channel_id))
  // 未知归属永远排在最后。
  return [...rest.filter((channel) => channel.channel_id !== null), ...rest.filter((channel) => channel.channel_id === null)]
})

const scale = computed(() => {
  if (props.metric === 'pass_rate') return 1
  return Math.max(0, ...ranked.value.map((channel) => metricValue(channel.summary, props.metric) ?? 0))
})

function share(channel: ComparisonChannel): number {
  const value = metricValue(channel.summary, props.metric)
  if (value === null || scale.value <= 0) return 0
  return Math.min(100, (value / scale.value) * 100)
}

function nameOf(channel: ComparisonChannel): string {
  return channel.channel_name ?? channel.channel_id ?? '未知归属'
}

function note(channel: ComparisonChannel): string | null {
  if (channel.channel_id === null) return '归属无法精确确认，不按名称猜测，也不参加排行'
  const summary = channel.summary
  const low = lowSampleNote(summary, props.metric, props.thresholds)
  if (low) return `${low}，不参加排行`
  if (metricState(summary, props.metric) === 'no_data') {
    return summary.rounds === 0 ? '该范围内没有记录' : '没有可用于该指标的数据'
  }
  return null
}

function isSelected(channel: ComparisonChannel): boolean {
  return channel.channel_id === null ? props.unknownSelected : props.selectedChannelId === channel.channel_id
}

function pick(channel: ComparisonChannel) {
  if (channel.channel_id === null) emit('select-unknown')
  else emit('select-channel', channel.channel_id)
}
</script>

<template>
  <section aria-labelledby="comparison-rank-heading" class="min-w-0" data-testid="comparison-ranking">
    <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
      <h3 id="comparison-rank-heading" class="text-[13px] font-semibold">渠道对比</h3>
      <p class="text-[11px] text-muted-foreground">区间 · {{ descriptor.order }}</p>
    </div>

    <ol v-if="ranked.length > 0" class="mt-2 grid gap-1" data-testid="ranked-list">
      <li v-for="channel in ranked" :key="channel.channel_id ?? 'unknown'">
        <button
          type="button"
          class="grid w-full min-w-0 grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-2 gap-y-0.5 rounded-md border px-2 py-1.5 text-left transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring motion-reduce:transition-none"
          :class="isSelected(channel) ? 'border-primary/50 bg-primary/10' : 'border-transparent hover:bg-muted'"
          :aria-pressed="isSelected(channel)"
          :aria-busy="busy ? 'true' : undefined"
          :data-channel="channel.channel_id ?? 'unknown'"
          @click="pick(channel)"
        >
          <span class="flex min-w-0 items-center gap-1.5 text-xs font-semibold">
            <SeriesMark :index="seriesIndex(channel.channel_id)" />
            <span class="truncate">{{ nameOf(channel) }}</span>
          </span>
          <span class="font-mono text-xs font-semibold tabular-nums" data-testid="rank-value">
            {{ formatMetric(channel.summary, metric) }}
          </span>
          <span class="col-span-2 text-[11px] text-muted-foreground">
            {{ metricSupport(channel.summary, metric) }}
            <template v-if="setAsideNotes(channel.summary).length > 0">
              · 另有 {{ setAsideNotes(channel.summary).join('、') }}<template v-if="metric === 'pass_rate'">（不计入通过率）</template>
            </template>
          </span>
          <span class="col-span-2 h-1.5 overflow-hidden rounded bg-muted" aria-hidden="true">
            <span
              class="block h-full rounded"
              :style="{ width: `${share(channel)}%`, backgroundColor: `var(--chart-${(seriesIndex(channel.channel_id) % 8) + 1})` }"
            />
          </span>
        </button>
      </li>
    </ol>
    <p v-else class="mt-2 rounded-md border border-dashed px-2 py-2 text-[11px] text-muted-foreground" data-testid="rank-empty">
      当前指标没有可参加排行的渠道（样本不足、缺测或归属未知的渠道见下方）。
    </p>

    <template v-if="unranked.length > 0">
      <p class="mt-2 border-t pt-2 text-[11px] font-medium text-muted-foreground">样本少、暂无数据或归属未知</p>
      <ul class="mt-1 grid gap-1" data-testid="unranked-list">
        <li v-for="channel in unranked" :key="channel.channel_id ?? 'unknown'">
          <button
            type="button"
            class="grid w-full min-w-0 grid-cols-[minmax(0,1fr)_auto] items-baseline gap-x-2 gap-y-0.5 rounded-md border px-2 py-1.5 text-left transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring motion-reduce:transition-none"
            :class="isSelected(channel) ? 'border-primary/50 bg-primary/10' : 'border-transparent hover:bg-muted'"
            :aria-pressed="isSelected(channel)"
            :data-channel="channel.channel_id ?? 'unknown'"
            @click="pick(channel)"
          >
            <span class="flex min-w-0 items-center gap-1.5 text-xs font-semibold">
              <SeriesMark :index="seriesIndex(channel.channel_id)" hollow />
              <span class="truncate">{{ nameOf(channel) }}</span>
            </span>
            <span class="font-mono text-xs font-semibold tabular-nums text-muted-foreground" data-testid="rank-value">
              {{ formatMetric(channel.summary, metric) }}
            </span>
            <span class="col-span-2 text-[11px] text-muted-foreground">
              <template v-if="channel.summary.rounds > 0">{{ metricSupport(channel.summary, metric) }} · </template>
              {{ note(channel) ?? '' }}
            </span>
          </button>
        </li>
      </ul>
    </template>
  </section>
</template>
