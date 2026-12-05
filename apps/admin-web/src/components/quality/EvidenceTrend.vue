<script setup lang="ts">
import { computed } from 'vue'
import type { CheckKind, EvidenceItem } from '@/api/quality'
import { HelpTip } from '@/components/ui/help'
import { trendFromEvidence } from '@/lib/quality-trend'
import {
  checkKindLabel,
  formatCoverage,
  formatInt,
  formatMs,
  sourceCopy,
} from '@/lib/quality-format'

// 近 7 天每日柱图：只画所选测试类型自己的结果，不与其它测项合并。
// 数据只来自当前已加载的分页证据；某天没有该测项记录就留空（—），不补 0。
// 柱高 = 当天该测项「通过 ÷ 完成（通过 + 未通过）」；未测、证据不足、不适用不进分母。
// 点击某一天由父级下钻运行列表，再点一次取消。

interface DayPoint {
  /** 本地日期 YYYY-MM-DD。 */
  key: string
  /** MM-DD。 */
  label: string
  /** 当天含该测项的轮数。 */
  runs: number
  /** 当天该测项自己的尝试样本数。 */
  samples: number
  passed: number
  /** 完成样本：通过 + 未通过。 */
  done: number
  /** 0–1；没有完成样本时为 null。 */
  rate: number | null
}

const props = defineProps<{
  kind: CheckKind
  points: DayPoint[]
  /** 已加载且含该测项的证据；用于折叠明细，按来源分开。 */
  items: EvidenceItem[]
  selectedDay: string | null
  hasMore: boolean
  /** 已加载但落在近 7 天之外的该测项记录数。 */
  outsideWindow: number
}>()

const emit = defineEmits<{ 'select-day': [key: string | null] }>()

const kindLabel = computed(() => checkKindLabel(props.kind))
const rangeLabel = computed(() => {
  const first = props.points[0]
  const last = props.points[props.points.length - 1]
  return first && last ? `${first.label}–${last.label}` : ''
})
const totalSamples = computed(() => props.points.reduce((sum, point) => sum + point.samples, 0))
const hasAny = computed(() => props.points.some((point) => point.runs > 0))

function percentText(point: DayPoint): string {
  return point.rate === null ? '—' : `${Math.round(point.rate * 100)}%`
}

function barHeight(point: DayPoint): string {
  if (point.rate === null) return '3px'
  return `${Math.max(6, Math.min(100, point.rate * 100))}%`
}

function ariaLabel(point: DayPoint): string {
  const rate = point.rate === null ? '暂无完成样本' : `通过率 ${percentText(point)}`
  return `${point.label}：${point.runs} 轮，样本 ${point.samples} 次，${rate}`
}

function toggle(point: DayPoint) {
  emit('select-day', props.selectedDay === point.key ? null : point.key)
}

// 折叠明细：按来源分开，保留延迟与缓存统计；只取该测项。
const detailBuckets = computed(() =>
  trendFromEvidence(props.items).checkBuckets.filter((bucket) => bucket.kind === props.kind),
)
</script>

<template>
  <section
    aria-labelledby="trend-heading"
    class="min-w-0 rounded-lg border border-primary/25 bg-card p-3"
    data-testid="kind-chart"
  >
    <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
      <div class="flex items-center gap-1.5">
        <h3 id="trend-heading" class="text-sm font-semibold">{{ kindLabel }} · 近 7 天每日</h3>
        <HelpTip label="图表口径">
          柱高为当天该测试类型的「通过 ÷ 完成」，未测、证据不足与不适用不进分母；只覆盖当前已加载的分页证据，不是完整聚合。
          点击某一天下钻到运行记录，再点一次取消。
        </HelpTip>
      </div>
      <p class="text-[11px] text-muted-foreground tabular-nums">
        {{ rangeLabel }} · 样本 {{ formatInt(totalSamples) }} 次
      </p>
    </div>

    <div class="mt-2 flex h-32 items-end gap-1.5" role="group" aria-label="每日通过率柱状图">
      <button
        v-for="point in points"
        :key="point.key"
        type="button"
        class="group flex h-full min-w-0 flex-1 flex-col items-center justify-end gap-0.5 rounded focus-visible:outline-2 focus-visible:outline-ring"
        :class="selectedDay === point.key ? 'bg-primary/10' : 'hover:bg-primary/5'"
        :data-day="point.key"
        :aria-label="ariaLabel(point)"
        :aria-pressed="selectedDay === point.key"
        @click="toggle(point)"
      >
        <span class="text-[10px] text-muted-foreground tabular-nums">{{ percentText(point) }}</span>
        <span
          class="w-full rounded-t bg-primary/70 transition-colors group-hover:bg-primary"
          :style="{ height: barHeight(point) }"
        />
        <span
          class="text-[10px]"
          :class="selectedDay === point.key ? 'font-medium text-primary' : 'text-muted-foreground'"
        >
          {{ point.label }}
        </span>
        <span class="text-[9px] text-muted-foreground tabular-nums">
          {{ point.runs }} 轮 · {{ point.samples }} 次
        </span>
      </button>
    </div>

    <p v-if="!hasAny" class="mt-2 text-[11px] text-muted-foreground" data-state="chart-empty">
      近 7 天没有已加载的「{{ kindLabel }}」记录；这不等于通过或零样本。
    </p>
    <p v-if="outsideWindow > 0" class="mt-2 text-[11px] text-muted-foreground">
      另有 {{ outsideWindow }} 条更早或时间无法识别的记录未画入图中，仍在下方列表。
    </p>
    <p v-if="hasMore" class="mt-1 text-[11px] text-muted-foreground">
      后面还有未加载的证据，图中数字只覆盖已加载部分。
    </p>

    <details v-if="detailBuckets.length > 0" class="mt-2 border-t pt-2" data-testid="kind-detail">
      <summary class="cursor-pointer text-[11px] text-muted-foreground">
        按来源的延迟与缓存明细（{{ detailBuckets.length }}）
      </summary>
      <div class="mt-2 overflow-x-auto">
        <table class="w-full border-collapse text-xs">
          <caption class="sr-only">
            {{ kindLabel }}按时间桶与来源的样本覆盖、延迟和缓存命中；夹具与模拟不与正式实测合并。
          </caption>
          <thead>
            <tr class="border-b bg-muted/60 text-left text-muted-foreground">
              <th scope="col" class="px-2 py-1.5 font-medium">时间</th>
              <th scope="col" class="px-2 py-1.5 font-medium">来源</th>
              <th scope="col" class="px-2 py-1.5 font-medium">样本覆盖</th>
              <th scope="col" class="px-2 py-1.5 font-medium">p50 延迟</th>
              <th scope="col" class="px-2 py-1.5 font-medium">p95 延迟</th>
              <th scope="col" class="px-2 py-1.5 font-medium">缓存命中/字段</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="bucket in detailBuckets" :key="bucket.key" class="border-b last:border-b-0">
              <td class="px-2 py-1.5 whitespace-nowrap tabular-nums">{{ bucket.label }}</td>
              <td class="px-2 py-1.5 whitespace-nowrap">{{ sourceCopy(bucket.source).text }}</td>
              <td class="px-2 py-1.5 tabular-nums">
                {{ formatCoverage(bucket.successful, bucket.attempted) }}
              </td>
              <td class="px-2 py-1.5 tabular-nums">
                {{ bucket.p50 === null ? '—' : formatMs(bucket.p50) }}
              </td>
              <td class="px-2 py-1.5 tabular-nums">
                {{ bucket.p95 === null ? '—' : formatMs(bucket.p95) }}
              </td>
              <td class="px-2 py-1.5 tabular-nums">
                {{ bucket.cacheFields === 0 ? '—' : `${bucket.cacheHits} / ${bucket.cacheFields}` }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </details>
  </section>
</template>
