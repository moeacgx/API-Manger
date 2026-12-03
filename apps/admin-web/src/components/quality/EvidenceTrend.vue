<script setup lang="ts">
import { computed } from 'vue'
import type { EvidenceItem, Source } from '@/api/quality'
import type { RoundBucket } from '@/lib/quality-trend'
import { chartMaximum, trendFromEvidence } from '@/lib/quality-trend'
import {
  checkKindLabel,
  formatCoverage,
  formatMs,
  formatInt,
  sourceCopy,
} from '@/lib/quality-format'

// 趋势只用当前已加载的分页证据；图表是辅助，表格才是可读的数据。
// 夹具/模拟与正式实测分开计数，不合并比率。

const props = defineProps<{
  items: EvidenceItem[]
  hasMore: boolean
}>()

const trend = computed(() => trendFromEvidence(props.items))

const WIDTH = 640
const HEIGHT = 200
const PAD = { top: 16, right: 12, bottom: 38, left: 44 }
const PLOT_W = WIDTH - PAD.left - PAD.right
const PLOT_H = HEIGHT - PAD.top - PAD.bottom

const groups = computed(() => {
  const map = new Map<number, { startMs: number; label: string; buckets: RoundBucket[] }>()
  for (const bucket of trend.value.roundBuckets) {
    const group = map.get(bucket.startMs) ?? {
      startMs: bucket.startMs,
      label: bucket.label,
      buckets: [],
    }
    group.buckets.push(bucket)
    map.set(bucket.startMs, group)
  }
  return [...map.values()].sort((a, b) => a.startMs - b.startMs)
})

const maximum = computed(() => chartMaximum(trend.value))
const seriesCount = computed(() => Math.max(1, trend.value.sources.length))
const groupWidth = computed(() => PLOT_W / Math.max(groups.value.length, 1))
const barWidth = computed(() =>
  Math.min(28, Math.max(4, (groupWidth.value * 0.7) / seriesCount.value)),
)

const bars = computed(() => {
  const result: {
    key: string
    x: number
    y: number
    width: number
    height: number
    source: Source
  }[] = []
  groups.value.forEach((group, index) => {
    const center = PAD.left + groupWidth.value * (index + 0.5)
    const count = group.buckets.length
    const totalWidth = barWidth.value * count
    group.buckets.forEach((bucket, position) => {
      const raw = maximum.value > 0 ? (bucket.rounds / maximum.value) * PLOT_H : 0
      const height = bucket.rounds === 0 ? 0 : Math.max(2, raw)
      result.push({
        key: bucket.key,
        x: center - totalWidth / 2 + position * barWidth.value,
        y: PAD.top + PLOT_H - height,
        width: Math.max(1, barWidth.value - 1),
        height,
        source: bucket.source,
      })
    })
  })
  return result
})

const yTicks = computed(() => {
  const values = [...new Set([0, Math.round(maximum.value / 2), maximum.value])].sort(
    (a, b) => a - b,
  )
  return values.map((value) => ({
    value,
    y: PAD.top + PLOT_H - (maximum.value > 0 ? (value / maximum.value) * PLOT_H : 0),
  }))
})

const xLabels = computed(() => {
  const step = Math.max(1, Math.ceil(groups.value.length / 6))
  return groups.value.map((group, index) => ({
    key: group.startMs,
    label: group.label,
    x: PAD.left + groupWidth.value * (index + 0.5),
    show: index % step === 0 || index === groups.value.length - 1,
  }))
})

function barClass(source: Source): string {
  return source === 'authorized_trial' ? 'fill-primary' : ''
}

function barFill(source: Source): string | undefined {
  if (source === 'authorized_trial') return undefined
  return source === 'protocol_fixture' ? 'url(#quality-hatch)' : 'url(#quality-dots)'
}

const summary = computed(() => {
  const mixed = trend.value.sources.some((source) => source !== 'authorized_trial')
  return [
    `轮次趋势图：${groups.value.length} 个时间桶，${trend.value.used} 条已加载证据。`,
    mixed ? '夹具与模拟来源单独计数，不与正式实测合并。' : '',
    '具体数字见下方表格。',
  ]
    .filter(Boolean)
    .join(' ')
})

const granularityLabel = computed(() =>
  trend.value.granularity === 'hour' ? '按小时' : '按天',
)
</script>

<template>
  <section aria-labelledby="trend-heading" class="space-y-3">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
      <h3 id="trend-heading" class="text-sm font-semibold">趋势与统计</h3>
      <p class="text-xs text-muted-foreground">
        口径：仅当前已加载的分页证据，不是完整聚合
      </p>
    </div>

    <p v-if="trend.used === 0" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground">
      当前没有可统计的证据。
    </p>

    <template v-else>
      <p class="text-xs leading-relaxed text-muted-foreground">
        图表{{ granularityLabel }}分组的轮数；共 {{ formatInt(trend.used) }} 条证据参与统计。
        <template v-if="hasMore">后面还有未加载的证据，这里的数字只覆盖已加载部分。</template>
        <template v-if="trend.invalid > 0">
          另有 {{ trend.invalid }} 条证据的记录时间无法识别，未计入。
        </template>
      </p>

      <figure class="rounded-lg border bg-card p-3">
        <svg
          :viewBox="`0 0 ${WIDTH} ${HEIGHT}`"
          class="h-48 w-full"
          role="img"
          :aria-label="summary"
        >
          <defs>
            <pattern
              id="quality-hatch"
              width="6"
              height="6"
              patternUnits="userSpaceOnUse"
              patternTransform="rotate(45)"
            >
              <line x1="0" y1="0" x2="0" y2="6" class="stroke-warning" stroke-width="2" />
            </pattern>
            <pattern id="quality-dots" width="5" height="5" patternUnits="userSpaceOnUse">
              <circle cx="1" cy="1" r="1" class="fill-muted-foreground" />
            </pattern>
          </defs>

          <g v-for="tick in yTicks" :key="tick.value">
            <line
              :x1="PAD.left"
              :x2="WIDTH - PAD.right"
              :y1="tick.y"
              :y2="tick.y"
              class="stroke-border"
              stroke-width="1"
            />
            <text
              :x="PAD.left - 8"
              :y="tick.y + 4"
              text-anchor="end"
              class="fill-muted-foreground text-[10px]"
            >
              {{ tick.value }}
            </text>
          </g>

          <rect
            v-for="bar in bars"
            :key="bar.key"
            :x="bar.x"
            :y="bar.y"
            :width="bar.width"
            :height="bar.height"
            :class="barClass(bar.source)"
            :fill="barFill(bar.source)"
            rx="2"
          />

          <text
            v-for="label in xLabels"
            v-show="label.show"
            :key="label.key"
            :x="label.x"
            :y="HEIGHT - 14"
            text-anchor="middle"
            class="fill-muted-foreground text-[10px]"
          >
            {{ label.label }}
          </text>

          <line
            :x1="PAD.left"
            :x2="WIDTH - PAD.right"
            :y1="PAD.top + PLOT_H"
            :y2="PAD.top + PLOT_H"
            class="stroke-border"
            stroke-width="1"
          />
        </svg>

        <figcaption class="mt-2 flex flex-wrap gap-3 text-xs">
          <span
            v-for="source in trend.sources"
            :key="source"
            class="inline-flex items-center gap-1.5 text-muted-foreground"
          >
            <svg class="size-3" viewBox="0 0 12 12" aria-hidden="true">
              <rect
                width="12"
                height="12"
                rx="2"
                :class="barClass(source)"
                :fill="barFill(source)"
              />
            </svg>
            {{ sourceCopy(source).text }}
          </span>
        </figcaption>
      </figure>

      <div class="overflow-x-auto rounded-lg border bg-card">
        <table class="w-full border-collapse text-xs">
          <caption class="px-3 pt-3 text-left text-xs text-muted-foreground">
            轮次与请求：一条证据是一轮，分母是轮数；合计按来源分别给出，不跨来源合并。
          </caption>
          <thead>
            <tr class="border-b bg-muted/60 text-left text-muted-foreground">
              <th scope="col" class="px-3 py-2 font-medium">时间</th>
              <th scope="col" class="px-3 py-2 font-medium">来源</th>
              <th scope="col" class="px-3 py-2 font-medium">轮数</th>
              <th scope="col" class="px-3 py-2 font-medium">通过</th>
              <th scope="col" class="px-3 py-2 font-medium">未通过</th>
              <th scope="col" class="px-3 py-2 font-medium">其他</th>
              <th scope="col" class="px-3 py-2 font-medium">请求</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="bucket in trend.roundBuckets"
              :key="bucket.key"
              class="border-b last:border-b-0"
            >
              <td class="px-3 py-2 whitespace-nowrap tabular-nums">{{ bucket.label }}</td>
              <td class="px-3 py-2 whitespace-nowrap">{{ sourceCopy(bucket.source).text }}</td>
              <td class="px-3 py-2 tabular-nums">{{ bucket.rounds }}</td>
              <td class="px-3 py-2 tabular-nums">{{ bucket.passed }}</td>
              <td class="px-3 py-2 tabular-nums">{{ bucket.failed }}</td>
              <td class="px-3 py-2 tabular-nums">{{ bucket.other }}</td>
              <td class="px-3 py-2 tabular-nums">{{ formatInt(bucket.requests) }}</td>
            </tr>
          </tbody>
          <tfoot>
            <tr
              v-for="total in trend.totals"
              :key="`total-${total.source}`"
              class="border-t bg-muted/40"
            >
              <td class="px-3 py-2" colspan="2">
                合计 · {{ sourceCopy(total.source).text }}
              </td>
              <td class="px-3 py-2 tabular-nums">{{ total.rounds }}</td>
              <td class="px-3 py-2 tabular-nums">{{ total.passed }}</td>
              <td class="px-3 py-2 tabular-nums">{{ total.failed }}</td>
              <td class="px-3 py-2 tabular-nums">{{ total.other }}</td>
              <td class="px-3 py-2 tabular-nums">{{ formatInt(total.requests) }}</td>
            </tr>
          </tfoot>
        </table>
      </div>

      <div class="overflow-x-auto rounded-lg border bg-card">
        <table class="w-full border-collapse text-xs">
          <caption class="px-3 pt-3 text-left text-xs text-muted-foreground">
            测项样本：每个测项有自己的样本集，分母是该测项的尝试数；不同测项不相加。
          </caption>
          <thead>
            <tr class="border-b bg-muted/60 text-left text-muted-foreground">
              <th scope="col" class="px-3 py-2 font-medium">时间</th>
              <th scope="col" class="px-3 py-2 font-medium">来源</th>
              <th scope="col" class="px-3 py-2 font-medium">测项</th>
              <th scope="col" class="px-3 py-2 font-medium">样本覆盖</th>
              <th scope="col" class="px-3 py-2 font-medium">p50 延迟</th>
              <th scope="col" class="px-3 py-2 font-medium">p95 延迟</th>
              <th scope="col" class="px-3 py-2 font-medium">缓存命中/字段</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="bucket in trend.checkBuckets"
              :key="bucket.key"
              class="border-b last:border-b-0"
            >
              <td class="px-3 py-2 whitespace-nowrap tabular-nums">{{ bucket.label }}</td>
              <td class="px-3 py-2 whitespace-nowrap">{{ sourceCopy(bucket.source).text }}</td>
              <td class="px-3 py-2 whitespace-nowrap">{{ checkKindLabel(bucket.kind) }}</td>
              <td class="px-3 py-2 tabular-nums">
                {{ formatCoverage(bucket.successful, bucket.attempted) }}
              </td>
              <td class="px-3 py-2 tabular-nums">
                {{ bucket.p50 === null ? '—' : formatMs(bucket.p50) }}
              </td>
              <td class="px-3 py-2 tabular-nums">
                {{ bucket.p95 === null ? '—' : formatMs(bucket.p95) }}
              </td>
              <td class="px-3 py-2 tabular-nums">
                {{ bucket.cacheFields === 0 ? '—' : `${bucket.cacheHits} / ${bucket.cacheFields}` }}
              </td>
            </tr>
            <tr v-if="trend.checkBuckets.length === 0">
              <td colspan="7" class="px-3 py-3 text-muted-foreground">
                已加载的证据里没有测项统计；这不代表通过或零样本。
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </template>
  </section>
</template>
