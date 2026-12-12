<script setup lang="ts">
import { computed, ref } from 'vue'
import { ChevronLeft, ChevronRight } from '@lucide/vue'
import type {
  ComparisonChannel,
  ComparisonRanking,
  ComparisonThresholds,
} from '@/api/quality-comparison'
import { Button } from '@/components/ui/button'
import {
  chartValue,
  dateLabel,
  formatMetric,
  lowSampleNote,
  metricDescriptor,
  metricState,
  metricSupport,
  niceCeiling,
  type ComparisonMetricKey,
} from '@/lib/quality-comparison'
import { formatInt } from '@/lib/quality-format'
import SeriesMark from './SeriesMark.vue'

// 每日趋势：折线图 + 键盘可读的数据表 + 日期选择器。
// - 折线只连接有数据的相邻日期；缺测（null）断线，真实 0 画在零线上。
// - 空心标记 = 该点样本少（服务端低样本状态）。
// - 折线是视觉辅助，对读屏隐藏并给出文字摘要；完整数值在数据表里，日期可用选择器或前后按钮切换。
// - 悬停/聚焦只改变读数，点击/选择才改变下钻；不使用任何入场动画。

const props = defineProps<{
  channels: ComparisonChannel[]
  ranking: ComparisonRanking
  metric: ComparisonMetricKey
  thresholds: ComparisonThresholds
  dates: string[]
  selectedDate: string | null
  selectedChannelId: string | null
  unknownSelected: boolean
  seriesIndex: (id: string | null) => number
  busy?: boolean
}>()

const emit = defineEmits<{ 'select-date': [date: string | null] }>()

/** 图中最多画 8 条线，其余渠道仍完整出现在数据表里。 */
const MAX_DRAWN = 8

const descriptor = computed(() => metricDescriptor(props.metric))
const hoverDate = ref<string | null>(null)

function nameOf(channel: ComparisonChannel): string {
  return channel.channel_name ?? channel.channel_id ?? '未知归属'
}

function isSelectedChannel(channel: ComparisonChannel): boolean {
  return channel.channel_id === null ? props.unknownSelected : props.selectedChannelId === channel.channel_id
}

const drawn = computed(() => {
  const order = props.ranking[props.metric]
  const score = (channel: ComparisonChannel): number => {
    if (isSelectedChannel(channel)) return -2
    if (channel.channel_id === null) return 10_000
    const rank = order.indexOf(channel.channel_id)
    return rank === -1 ? 5_000 : rank
  }
  return [...props.channels].sort((a, b) => score(a) - score(b)).slice(0, MAX_DRAWN)
})

const hiddenSeries = computed(() => Math.max(0, props.channels.length - drawn.value.length))

function cellOf(channel: ComparisonChannel, date: string) {
  return channel.daily.find((entry) => entry.date === date)?.summary ?? null
}

const scaleMax = computed(() => {
  if (props.metric === 'pass_rate') return 100
  let max = 0
  for (const channel of drawn.value) {
    for (const day of channel.daily) max = Math.max(max, chartValue(day.summary, props.metric) ?? 0)
  }
  return niceCeiling(max)
})

const ticks = computed(() => [4, 3, 2, 1, 0].map((step) => (step * scaleMax.value) / 4))

function tickText(value: number): string {
  return props.metric === 'pass_rate' ? `${Math.round(value)}%` : formatInt(value)
}

function xPercent(index: number): number {
  return ((index + 0.5) / Math.max(1, props.dates.length)) * 100
}

function yPercent(value: number): number {
  return 100 - (value / scaleMax.value) * 100
}

interface Point {
  date: string
  x: number
  y: number
  hollow: boolean
}

function pointsOf(channel: ComparisonChannel): (Point | null)[] {
  return props.dates.map((date, index) => {
    const summary = cellOf(channel, date)
    const value = summary ? chartValue(summary, props.metric) : null
    if (!summary || value === null) return null
    return {
      date,
      x: xPercent(index),
      y: yPercent(value),
      hollow: metricState(summary, props.metric) === 'low_sample',
    }
  })
}

function pathOf(points: (Point | null)[]): string {
  let path = ''
  let pen = false
  for (const point of points) {
    if (!point) {
      pen = false
      continue
    }
    path += `${pen ? 'L' : 'M'}${point.x.toFixed(2)},${point.y.toFixed(2)} `
    pen = true
  }
  return path.trim()
}

const series = computed(() =>
  drawn.value.map((channel) => {
    const points = pointsOf(channel)
    return {
      channel,
      points,
      marks: points.filter((point): point is Point => point !== null),
      path: pathOf(points),
      index: props.seriesIndex(channel.channel_id),
    }
  }),
)

const labelStep = computed(() => Math.max(1, Math.ceil(props.dates.length / 8)))

function showLabel(index: number): boolean {
  return props.dates.length <= 10 || index % labelStep.value === 0 || index === props.dates.length - 1
}

const readDate = computed(() => hoverDate.value ?? props.selectedDate)

const summaryLabel = computed(() => {
  const withData = series.value.filter((entry) => entry.points.some(Boolean)).length
  return `${descriptor.value.label}每日趋势：${props.dates.length} 天，${drawn.value.length} 个渠道，其中 ${withData} 个渠道有数据；折线图仅作视觉参考，完整数值见下方数据表。`
})

const dateIndex = computed(() => (props.selectedDate ? props.dates.indexOf(props.selectedDate) : -1))

function step(delta: -1 | 1) {
  if (props.dates.length === 0) return
  const next = dateIndex.value === -1 ? (delta === 1 ? 0 : props.dates.length - 1) : dateIndex.value + delta
  const target = props.dates[next]
  if (target) emit('select-date', target)
}

function onSelect(event: Event) {
  const value = (event.target as HTMLSelectElement).value
  emit('select-date', value === '' ? null : value)
}

function cellText(channel: ComparisonChannel, date: string): string {
  const summary = cellOf(channel, date)
  if (!summary) return '—'
  const text = formatMetric(summary, props.metric)
  return metricState(summary, props.metric) === 'low_sample' ? `${text}（样本少）` : text
}
</script>

<template>
  <section aria-labelledby="comparison-trend-heading" class="min-w-0" data-testid="comparison-trend">
    <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
      <h3 id="comparison-trend-heading" class="text-[13px] font-semibold">每日趋势</h3>
      <p class="text-[11px] text-muted-foreground">{{ descriptor.unit }}</p>
    </div>

    <div class="mt-2 grid grid-cols-[2.75rem_minmax(0,1fr)] gap-x-1">
      <div class="relative h-44 text-right font-mono text-[10px] text-muted-foreground tabular-nums" aria-hidden="true">
        <span
          v-for="(tick, index) in ticks"
          :key="tick"
          class="absolute right-0 -translate-y-1/2"
          :style="{ top: `${index * 25}%` }"
        >{{ tickText(tick) }}</span>
      </div>

      <div class="relative min-w-0">
        <div role="img" :aria-label="summaryLabel" class="relative h-44" data-testid="trend-plot">
          <svg
            class="absolute inset-0 size-full overflow-visible"
            viewBox="0 0 100 100"
            preserveAspectRatio="none"
            aria-hidden="true"
          >
            <line
              v-for="index in 5"
              :key="index"
              x1="0"
              x2="100"
              :y1="(index - 1) * 25"
              :y2="(index - 1) * 25"
              stroke="var(--border)"
              stroke-width="1"
              vector-effect="non-scaling-stroke"
            />
            <g
              v-for="entry in series"
              :key="entry.channel.channel_id ?? 'unknown'"
              :opacity="(selectedChannelId !== null || unknownSelected) && !isSelectedChannel(entry.channel) ? 0.3 : 1"
            >
              <path
                v-if="entry.path"
                :d="entry.path"
                fill="none"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                vector-effect="non-scaling-stroke"
                :style="{ stroke: `var(--chart-${(entry.index % 8) + 1})` }"
                :stroke-dasharray="entry.channel.channel_id === null ? '4 3' : undefined"
              />
            </g>
          </svg>

          <div
            v-if="readDate && dates.includes(readDate)"
            class="pointer-events-none absolute inset-y-0 border-b-2 border-primary bg-primary/10"
            :style="{ left: `${(dates.indexOf(readDate) / dates.length) * 100}%`, width: `${100 / dates.length}%` }"
            data-testid="trend-read-column"
          />

          <template v-for="entry in series" :key="`marks-${entry.channel.channel_id ?? 'unknown'}`">
            <span
              v-for="point in entry.marks"
              :key="point.date"
              class="pointer-events-none absolute -translate-x-1/2 -translate-y-1/2"
              :style="{ left: `${point.x}%`, top: `${point.y}%`, opacity: (selectedChannelId !== null || unknownSelected) && !isSelectedChannel(entry.channel) ? 0.3 : 1 }"
            >
              <SeriesMark :index="entry.index" :hollow="point.hollow" />
            </span>
          </template>
        </div>

        <!-- 指针辅助：点击某一天选择日期。键盘与读屏改用下方的日期选择器与数据表，避免几十个无意义的 Tab 停靠点。 -->
        <div
          class="absolute inset-x-0 top-0 grid h-44"
          :style="{ gridTemplateColumns: `repeat(${Math.max(1, dates.length)}, minmax(0, 1fr))` }"
          aria-hidden="true"
        >
          <button
            v-for="date in dates"
            :key="date"
            type="button"
            tabindex="-1"
            class="rounded-sm bg-transparent"
            :data-day="date"
            @click="emit('select-date', date)"
            @pointerenter="hoverDate = date"
            @pointerleave="hoverDate = null"
          />
        </div>

        <div class="relative mt-1 h-4 font-mono text-[10px] text-muted-foreground tabular-nums" aria-hidden="true">
          <span
            v-for="(date, index) in dates"
            v-show="showLabel(index)"
            :key="date"
            class="absolute -translate-x-1/2 whitespace-nowrap"
            :class="date === selectedDate ? 'font-bold text-primary' : ''"
            :style="{ left: `${xPercent(index)}%` }"
          >{{ dateLabel(date) }}</span>
        </div>
      </div>
    </div>

    <div class="mt-2 flex flex-wrap items-center gap-1.5" role="group" aria-label="选择日期">
      <Button
        variant="outline"
        size="sm"
        class="size-8 min-h-8 p-0"
        aria-label="上一天"
        :disabled="dates.length === 0 || dateIndex === 0"
        @click="step(-1)"
      >
        <ChevronLeft aria-hidden="true" />
      </Button>
      <label class="sr-only" for="comparison-date-select">日期</label>
      <select
        id="comparison-date-select"
        class="h-8 min-w-0 rounded-md border border-input bg-card px-2 text-xs focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        :value="selectedDate ?? ''"
        data-testid="date-select"
        @change="onSelect"
      >
        <option value="">全部日期（整个窗口）</option>
        <option v-for="date in dates" :key="date" :value="date">{{ date }}</option>
      </select>
      <Button
        variant="outline"
        size="sm"
        class="size-8 min-h-8 p-0"
        aria-label="下一天"
        :disabled="dates.length === 0 || dateIndex === dates.length - 1"
        @click="step(1)"
      >
        <ChevronRight aria-hidden="true" />
      </Button>
      <p v-if="hiddenSeries > 0" class="text-[11px] text-muted-foreground">
        图中画 {{ drawn.length }} 条线，另有 {{ hiddenSeries }} 个渠道见数据表。
      </p>
    </div>

    <div class="mt-2 min-h-[3.25rem] rounded-md bg-muted px-2 py-1.5 text-[11px] text-muted-foreground" aria-live="polite" data-testid="trend-readout">
      <template v-if="readDate">
        <strong class="mr-1 font-mono text-foreground tabular-nums">{{ readDate }}</strong>
        {{ selectedDate === readDate ? '已选日期' : '当日读数' }}
        <ul class="mt-0.5 flex flex-wrap gap-x-4 gap-y-0.5">
          <li v-for="entry in series" :key="entry.channel.channel_id ?? 'unknown'" class="inline-flex items-center gap-1">
            <SeriesMark :index="entry.index" />
            {{ nameOf(entry.channel) }}
            <b class="font-mono text-foreground tabular-nums">{{ cellText(entry.channel, readDate) }}</b>
            <span v-if="cellOf(entry.channel, readDate)">
              · {{ metricSupport(cellOf(entry.channel, readDate)!, metric) }}
              <template v-if="lowSampleNote(cellOf(entry.channel, readDate)!, metric, thresholds)">
                · {{ lowSampleNote(cellOf(entry.channel, readDate)!, metric, thresholds) }}
              </template>
            </span>
          </li>
        </ul>
      </template>
      <template v-else>读数：悬停某一天，或用日期选择器选择，查看每个渠道当天的数值。「—」表示当天没有记录。</template>
    </div>

    <details class="mt-2" data-testid="trend-table">
      <summary class="cursor-pointer rounded text-[11px] text-muted-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
        查看数据表（{{ channels.length }} 个渠道 × {{ dates.length }} 天）
      </summary>
      <div class="mt-1 overflow-x-auto">
        <table class="w-full border-collapse text-xs">
          <caption class="sr-only">
            {{ descriptor.label }}每日数据；「—」表示当天没有记录，0 是真实的零值，括号里的“样本少”表示低于服务端阈值。
          </caption>
          <thead>
            <tr class="border-b bg-muted/60 text-left text-muted-foreground">
              <th scope="col" class="px-2 py-1.5 font-medium">日期</th>
              <th v-for="channel in channels" :key="channel.channel_id ?? 'unknown'" scope="col" class="px-2 py-1.5 font-medium">
                {{ nameOf(channel) }}
              </th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="date in dates" :key="date" class="border-b last:border-b-0" :class="date === selectedDate ? 'bg-primary/10' : ''">
              <th scope="row" class="px-2 py-1 text-left font-normal">
                <button
                  type="button"
                  class="rounded px-1 font-mono tabular-nums underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
                  :aria-pressed="date === selectedDate"
                  :data-table-day="date"
                  @click="emit('select-date', date)"
                >{{ date }}</button>
              </th>
              <td v-for="channel in channels" :key="channel.channel_id ?? 'unknown'" class="px-2 py-1 font-mono whitespace-nowrap tabular-nums">
                {{ cellText(channel, date) }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </details>
  </section>
</template>
