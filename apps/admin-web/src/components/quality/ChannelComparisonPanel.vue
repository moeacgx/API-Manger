<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ChartLine, LoaderCircle, ShieldOff, TriangleAlert } from '@lucide/vue'
import type { CheckKind, EvidenceItem, Source } from '@/api/quality'
import {
  type ComparisonApi,
  type ComparisonBase,
  type ComparisonEvidenceItem,
  type ComparisonTimezone,
} from '@/api/quality-comparison'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { useChannelComparison } from '@/composables/useChannelComparison'
import { formatTimestamp } from '@/lib/catalog-format'
import {
  buildWindow,
  COMPARISON_METRICS,
  COMPARISON_TIMEZONES,
  COMPARISON_WINDOWS,
  dateLabel,
  deriveScopeOptions,
  EXCLUDED_LABELS,
  resolveScope,
  timezoneOption,
  toDrawerItem,
  versionKey,
  versionLabel,
  type ComparisonDrawerItem,
  type ComparisonMetricKey,
} from '@/lib/quality-comparison'
import { describeComparisonError } from '@/lib/quality-comparison-error'
import { isQualityRetryable } from '@/lib/quality-error'
import { checkKindLabel, formatInt, sourceCopy } from '@/lib/quality-format'
import ComparisonDrill from './ComparisonDrill.vue'
import ComparisonRanking from './ComparisonRanking.vue'
import ComparisonSpeed from './ComparisonSpeed.vue'
import ComparisonTrend from './ComparisonTrend.vue'

// 渠道质量对比：同一个模型、测项、证据来源与版本口径下，按稳定渠道 ID 比较。
// 路径：区间排行 → 选渠道与日期 → 精确分组与逐轮证据。
// - 全部数字来自服务端 channel-comparison-v1 汇总（有界、重新鉴权）；这里不回算分母、通过率或 P95，
//   也不用任何模拟数据填充。
// - 口径只从已加载的证据里发现（版本必须精确匹配，不会选“最新”或混合题库）；
//   模拟、协议夹具与正式实测永不合并，不同版本分开选择并显示被排除的轮数。
// - 线上请求量与账单不在这里：它们由线上运营与财务页面负责。

const props = defineProps<{
  planKey: string | null
  planVersion: number | null
  /** 已加载的证据：只用于发现可比较的口径与版本，不是汇总分母。 */
  items: EvidenceItem[]
  canEditChannel?: boolean
  /** 证据列表还有未加载的分页：口径发现只覆盖已加载部分，这里给出加载更多的入口。 */
  hasMore?: boolean
  loadingMore?: boolean
  /** 证据筛选正在缩小范围：给出清除筛选的入口（只发事件，由父层清除）。 */
  canClearFilters?: boolean
  /** 仅测试注入。 */
  api?: ComparisonApi
  /** 仅测试注入：时间窗口的“现在”。 */
  now?: () => Date
}>()

const emit = defineEmits<{
  'open-channel': [payload: { siteId: string; intent: 'groups' | 'edit' }]
  'open-evidence': [item: ComparisonDrawerItem]
  /** 读取授权被撤销（403）或会话失效（401）：父层必须立即清除由本面板派生的逐轮证据视图。 */
  revoke: []
  'load-more': []
  'clear-filters': []
}>()

const SELECT_CLASS =
  'h-8 w-full min-w-0 rounded-md border border-input bg-card px-2 text-[13px] text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring'

const modelChoice = ref<string | null>(null)
const kindChoice = ref<CheckKind | null>(null)
const sourceChoice = ref<Source | null>(null)
const versionChoice = ref<string | null>(null)
const windowDays = ref<number>(7)
const timezone = ref<ComparisonTimezone>('Asia/Shanghai')
const metric = ref<ComparisonMetricKey>('pass_rate')
/** 刷新时重新计算“今天”，让窗口跟上日期。 */
const clock = ref(0)

const scopeOptions = computed(() => deriveScopeOptions(props.items))
const resolved = computed(() =>
  resolveScope(scopeOptions.value, {
    model: modelChoice.value,
    kind: kindChoice.value,
    source: sourceChoice.value,
    version: versionChoice.value,
  }),
)

const comparisonWindow = computed(() => {
  void clock.value
  return buildWindow(windowDays.value, timezone.value, props.now ? props.now() : new Date())
})

const base = computed<ComparisonBase | null>(() => {
  const picked = resolved.value.selected
  if (!picked || !props.planKey || !props.planVersion) return null
  return {
    planVersion: props.planVersion,
    model: picked.model,
    checkKind: picked.checkKind,
    source: picked.source,
    from: comparisonWindow.value.from,
    until: comparisonWindow.value.until,
    timezone: timezone.value,
    executorVersion: picked.executorVersion,
    checkVersion: picked.checkVersion,
    sampleBankVersion: picked.sampleBankVersion,
    mappingVersion: picked.mappingVersion,
  }
})

const comparison = useChannelComparison(
  { planKey: () => props.planKey, base: () => base.value },
  { api: props.api },
)
const { state, selection } = comparison

// 撤权必须同步通知父层：抽屉等常驻视图持有逐轮证据副本，不能等到下一次渲染。
watch(
  state,
  (next) => {
    if (next.revoked && next.phase === 'error') emit('revoke')
  },
  { flush: 'sync' },
)

const data = computed(() => state.value.data)
const selectionActive = computed(
  () => selection.value.channelId !== null || selection.value.unknownChannel || selection.value.date !== null,
)

/** 趋势与排行使用同一套系列序号：渠道在响应里的顺序，未知归属排在最后。 */
const seriesOrder = computed(() => {
  const map = new Map<string | null, number>()
  let index = 0
  for (const channel of data.value?.channels ?? []) {
    if (channel.channel_id !== null) map.set(channel.channel_id, index++)
  }
  map.set(null, index)
  return map
})
function seriesIndex(id: string | null): number {
  return seriesOrder.value.get(id) ?? 0
}

const windowText = computed(() => {
  const dates = comparisonWindow.value.dates
  const first = dates[0]
  const last = dates[dates.length - 1]
  return first && last ? `${dateLabel(first)}–${dateLabel(last)}（共 ${dates.length} 天）` : ''
})

const excludedEntries = computed(() => {
  const excluded = data.value?.coverage.excluded
  if (!excluded) return []
  return (Object.keys(EXCLUDED_LABELS) as (keyof typeof excluded)[])
    .filter((key) => excluded[key] > 0)
    .map((key) => ({ key, label: EXCLUDED_LABELS[key], count: excluded[key] }))
})

const loadedCount = computed(() => props.items.length)

const source = computed(() => (resolved.value.selected ? sourceCopy(resolved.value.selected.source) : null))

/** 阻塞性错误（读取汇总或所选范围失败）；“加载更多”失败只在下钻里提示。 */
const blockingError = computed(() => (state.value.phase === 'error' ? state.value.error : null))
const moreError = computed(() => (state.value.phase === 'ready' ? state.value.error : null))
const blockingCopy = computed(() => describeComparisonError(blockingError.value))

const drillError = computed(() => (data.value ? blockingError.value : null))

function pickModel(event: Event) {
  modelChoice.value = (event.target as HTMLSelectElement).value
  kindChoice.value = null
  sourceChoice.value = null
  versionChoice.value = null
}
function pickKind(event: Event) {
  kindChoice.value = (event.target as HTMLSelectElement).value as CheckKind
  sourceChoice.value = null
  versionChoice.value = null
}
function pickSource(next: Source) {
  sourceChoice.value = next
  versionChoice.value = null
}
function pickVersion(event: Event) {
  versionChoice.value = (event.target as HTMLSelectElement).value
}
function pickWindow(event: Event) {
  windowDays.value = Number((event.target as HTMLSelectElement).value)
}
function pickTimezone(event: Event) {
  timezone.value = (event.target as HTMLSelectElement).value as ComparisonTimezone
}

function onOpenChannel(payload: { siteId: string; intent: 'groups' | 'edit' }) {
  emit('open-channel', payload)
}
function onOpenEvidence(item: ComparisonEvidenceItem) {
  emit('open-evidence', toDrawerItem(item))
}

function refresh() {
  clock.value += 1
  void comparison.refresh()
}
</script>

<template>
  <section
    aria-labelledby="channel-comparison-heading"
    class="space-y-2 rounded-lg border border-primary/25 bg-card"
    data-testid="channel-comparison"
  >
    <header class="flex flex-wrap items-center justify-between gap-2 px-3 pt-2.5">
      <div class="flex items-center gap-2">
        <span class="inline-grid size-7 place-items-center rounded-lg bg-primary/10 text-primary" aria-hidden="true">
          <ChartLine class="size-4" />
        </span>
        <h3 id="channel-comparison-heading" class="text-sm font-semibold">渠道质量对比</h3>
        <HelpTip label="对比口径">
          只比较同一个模型、测项、证据来源与版本口径；渠道按稳定 ID 关联，归属无法确认的单列为“未知归属”，不按名称猜测。
          通过率 = 通过轮次 ÷（通过 + 未通过）；证据不足、未配置、不适用与预算耗尽单列，不进分母。
          P95 只合并有计时的成功原始样本（nearest-rank），不平均各分组的 P95。线上请求量与账单不在这里。
        </HelpTip>
      </div>
      <div role="group" aria-label="对比指标" class="flex flex-wrap gap-1 rounded-lg bg-muted p-1" data-testid="metric-switch">
        <button
          v-for="entry in COMPARISON_METRICS"
          :key="entry.key"
          type="button"
          class="min-h-8 rounded-md border px-2.5 text-xs transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring motion-reduce:transition-none"
          :class="
            metric === entry.key
              ? 'border-border bg-card font-semibold text-foreground'
              : 'border-transparent text-muted-foreground hover:text-foreground'
          "
          :aria-pressed="metric === entry.key"
          :data-metric="entry.key"
          @click="metric = entry.key"
        >
          {{ entry.label }}
        </button>
      </div>
    </header>

    <!-- 口径与窗口 -->
    <div v-if="scopeOptions.length > 0" class="grid gap-x-2 gap-y-2 px-3 sm:grid-cols-2 lg:grid-cols-[1.4fr_1fr_1.2fr_1fr_0.9fr]" data-testid="comparison-filters">
      <label class="grid gap-0.5 text-[11px] text-muted-foreground">
        模型
        <select :class="SELECT_CLASS" :value="resolved.selected?.model" data-testid="select-model" @change="pickModel">
          <option v-for="model in resolved.models" :key="model" :value="model">{{ model }}</option>
        </select>
      </label>
      <label class="grid gap-0.5 text-[11px] text-muted-foreground">
        测项
        <select :class="SELECT_CLASS" :value="resolved.selected?.checkKind" data-testid="select-kind" @change="pickKind">
          <option v-for="kind in resolved.kinds" :key="kind" :value="kind">{{ checkKindLabel(kind) }}</option>
        </select>
      </label>
      <div class="grid gap-0.5 text-[11px] text-muted-foreground">
        <span>证据来源（不合并）</span>
        <div role="group" aria-label="证据来源" class="flex flex-wrap gap-1">
          <button
            v-for="entry in resolved.sources"
            :key="entry"
            type="button"
            class="min-h-8 rounded-md border px-2 text-xs font-medium focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
            :class="
              resolved.selected?.source === entry
                ? 'border-primary bg-primary text-primary-foreground'
                : 'border-input bg-card text-foreground hover:bg-accent'
            "
            :aria-pressed="resolved.selected?.source === entry"
            :data-source="entry"
            @click="pickSource(entry)"
          >
            {{ sourceCopy(entry).text }}
          </button>
        </div>
      </div>
      <label class="grid gap-0.5 text-[11px] text-muted-foreground">
        时间范围
        <select :class="SELECT_CLASS" :value="windowDays" data-testid="select-window" @change="pickWindow">
          <option v-for="days in COMPARISON_WINDOWS" :key="days" :value="days">近 {{ days }} 天</option>
        </select>
      </label>
      <label class="grid gap-0.5 text-[11px] text-muted-foreground">
        时区
        <select :class="SELECT_CLASS" :value="timezone" data-testid="select-timezone" @change="pickTimezone">
          <option v-for="entry in COMPARISON_TIMEZONES" :key="entry.value" :value="entry.value">{{ entry.label }}</option>
        </select>
      </label>
      <label v-if="resolved.versions.length > 1" class="grid gap-0.5 text-[11px] text-muted-foreground sm:col-span-2 lg:col-span-5">
        版本口径（版本不同的证据不可比，须分开看）
        <select
          :class="SELECT_CLASS"
          :value="resolved.selected ? versionKey(resolved.selected) : ''"
          data-testid="select-version"
          @change="pickVersion"
        >
          <option v-for="option in resolved.versions" :key="versionKey(option)" :value="versionKey(option)">
            {{ versionLabel(option) }}（已加载 {{ option.rounds }} 轮）
          </option>
        </select>
      </label>
    </div>

    <!-- 窗口、时区、分母与覆盖 -->
    <div
      v-if="scopeOptions.length > 0"
      class="mx-3 flex flex-wrap items-center gap-x-3 gap-y-1 border-y py-1.5 text-[11px] text-muted-foreground"
      data-testid="comparison-scope"
    >
      <span class="tabular-nums" data-testid="scope-window">{{ windowText }} · {{ timezoneOption(timezone).label }}</span>
      <Badge v-if="source" :variant="source.tone" class="px-1.5 py-0 text-[11px]" data-testid="scope-source">
        <component :is="source.icon" aria-hidden="true" />
        {{ source.text }}
      </Badge>
      <template v-if="data">
        <span class="tabular-nums" data-testid="scope-coverage">
          纳入 {{ formatInt(data.coverage.included_rounds) }} / 候选 {{ formatInt(data.coverage.candidate_rounds) }} 轮
          <template v-if="excludedEntries.length > 0">
            · 已排除
            <span v-for="(entry, index) in excludedEntries" :key="entry.key" :data-excluded="entry.key">
              {{ entry.label }} {{ entry.count }}<template v-if="index < excludedEntries.length - 1">、</template>
            </span>
          </template>
        </span>
        <span class="tabular-nums">读取于 {{ formatTimestamp(data.coverage.observed_at) }}</span>
      </template>
      <span v-if="state.phase === 'loading' && data" role="status" class="inline-flex items-center gap-1">
        <LoaderCircle class="size-3.5 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在更新…
      </span>
      <Button variant="ghost" size="sm" class="ml-auto min-h-7 px-2 text-xs" :disabled="state.phase === 'loading'" data-testid="comparison-refresh" @click="refresh">
        刷新
      </Button>
    </div>

    <!-- 常驻说明：选择项的来源与范围 -->
    <p
      v-if="scopeOptions.length > 0"
      class="mx-3 flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-muted-foreground"
      data-testid="scope-discovery-note"
    >
      <span>
        模型、测项、来源与版本只从已加载的 {{ formatInt(loadedCount) }} 条历史证据里发现，不是全部历史；
        <template v-if="hasMore">还有未加载的证据，加载更多后可能出现更多口径。</template>
        <template v-else>已加载的证据之外没有其他可选口径。</template>
      </span>
      <Button v-if="hasMore" variant="ghost" size="sm" class="min-h-7 px-2 text-xs" :disabled="loadingMore" @click="emit('load-more')">
        {{ loadingMore ? '加载中…' : '加载更多证据' }}
      </Button>
    </p>

    <!-- 没有口径可比：入口保留，写明范围只来自已加载的证据，并给出现有的安全入口 -->
    <div v-if="scopeOptions.length === 0" class="mx-3 mb-3 rounded-lg border border-dashed p-5 text-center" data-testid="comparison-no-scope">
      <p class="font-medium">{{ loadedCount === 0 ? '暂无可比历史' : '已加载的证据里没有可比口径' }}</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        口径（模型、测项、来源与各项版本）只从已加载的 {{ formatInt(loadedCount) }} 条历史证据里发现，不是全部历史，也没有单独的模型列表。
        <template v-if="hasMore">还有未加载的证据，加载更多后可能出现可选的口径。</template>
        <template v-if="canClearFilters">当前的证据筛选缩小了范围，清除筛选后再看。</template>
        <template v-if="!hasMore && !canClearFilters">当前没有含测项结果的可展示证据；这不表示这些渠道没有历史，也不是通过或 0%。</template>
      </p>
      <div v-if="hasMore || canClearFilters" class="mt-3 flex flex-wrap items-center justify-center gap-2">
        <Button v-if="hasMore" variant="outline" size="sm" :disabled="loadingMore" @click="emit('load-more')">
          {{ loadingMore ? '加载中…' : '加载更多证据' }}
        </Button>
        <Button v-if="canClearFilters" variant="outline" size="sm" @click="emit('clear-filters')">清除筛选</Button>
      </div>
    </div>

    <template v-else>
      <!-- 撤权：此前读到的数据已清除 -->
      <Alert v-if="state.revoked" variant="destructive" class="mx-3" data-testid="comparison-revoked">
        <ShieldOff class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ blockingCopy.title }}</AlertTitle>
          <AlertDescription>{{ blockingCopy.detail }}</AlertDescription>
        </div>
      </Alert>

      <p v-else-if="state.phase === 'loading' && !data" role="status" class="mx-3 mb-3 flex items-center gap-2 rounded-lg border bg-card p-3 text-sm text-muted-foreground">
        <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取渠道对比…
      </p>

      <Alert v-else-if="state.phase === 'error' && !data" variant="destructive" class="mx-3" data-testid="comparison-error">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ blockingCopy.title }}</AlertTitle>
          <AlertDescription>
            {{ blockingCopy.detail }}
            <div v-if="isQualityRetryable(blockingError)" class="mt-2">
              <Button variant="outline" size="sm" @click="refresh">重试</Button>
            </div>
          </AlertDescription>
        </div>
      </Alert>

      <template v-else-if="data">
        <p
          v-if="data.coverage.excluded.other_version > 0"
          class="mx-3 rounded-md border border-dashed border-warning/40 bg-warning-soft/40 px-2 py-1.5 text-[11px] text-warning"
          data-testid="other-version-note"
        >
          另有 {{ data.coverage.excluded.other_version }} 轮因版本口径与所选不同，未计入下面任何数字。
          <template v-if="resolved.versions.length > 1">在「版本口径」里切换后可单独查看。</template>
          <template v-else>已加载的证据里没有其他可选版本；它们不会与当前版本混合。</template>
        </p>

        <div
          v-if="data.coverage.included_rounds === 0"
          class="mx-3 rounded-lg border border-dashed p-5 text-center"
          data-testid="comparison-empty"
        >
          <p class="font-medium">该范围暂无可比证据</p>
          <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
            窗口内没有同时满足所选模型、测项、来源与版本的证据。这表示缺测，不等于通过，也不是 0%。
            可以换一个时间范围或口径，上面的“已排除”说明了候选轮次去了哪里。
          </p>
        </div>

        <div v-else class="grid gap-x-4 gap-y-3 px-3 lg:grid-cols-[minmax(15rem,0.72fr)_minmax(0,1.28fr)]">
          <ComparisonRanking
            :channels="data.channels"
            :ranking="data.ranking"
            :metric="metric"
            :thresholds="data.thresholds"
            :selected-channel-id="selection.channelId"
            :unknown-selected="selection.unknownChannel"
            :series-index="seriesIndex"
            :busy="state.phase === 'loading'"
            @select-channel="comparison.selectChannel($event)"
            @select-unknown="comparison.selectUnknown()"
          />
          <ComparisonTrend
            :channels="data.channels"
            :ranking="data.ranking"
            :metric="metric"
            :thresholds="data.thresholds"
            :dates="comparisonWindow.dates"
            :selected-date="selection.date"
            :selected-channel-id="selection.channelId"
            :unknown-selected="selection.unknownChannel"
            :series-index="seriesIndex"
            @select-date="comparison.selectDate($event)"
          />
        </div>

        <div v-if="data.coverage.included_rounds > 0" class="px-3">
          <ComparisonSpeed
            :channels="data.channels"
            :selected-channel-id="selection.channelId"
            :unknown-selected="selection.unknownChannel"
            @select-channel="comparison.selectChannel($event)"
            @select-unknown="comparison.selectUnknown()"
          />
        </div>

        <div v-if="selectionActive" class="px-3">
          <ComparisonDrill
            :data="data"
            :channels="data.channels"
            :evidence="state.evidence"
            :metric="metric"
            :can-edit-channel="canEditChannel"
            :loading="state.phase === 'loading'"
            :loading-more="state.loadingMore"
            :error="drillError"
            :more-error="moreError"
            :drift="state.drift"
            @clear="comparison.clearSelection()"
            @load-more="comparison.loadMore()"
            @retry="comparison.refresh()"
            @open-evidence="onOpenEvidence"
            @open-channel="onOpenChannel"
          />
        </div>
        <p v-else class="mx-3 rounded-md border border-dashed px-3 py-2 text-[11px] text-muted-foreground" data-testid="drill-hint">
          在左侧选一个渠道、在趋势里选一天，就能看到当天的上游分组与逐轮证据。
        </p>

        <!-- 次级：版本与口径详情 -->
        <details class="mx-3 border-t py-2" data-testid="comparison-details">
          <summary class="cursor-pointer rounded text-[11px] text-muted-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
            数据口径与版本
          </summary>
          <dl class="mt-2 grid gap-x-4 gap-y-1 text-[11px] sm:grid-cols-2">
            <div><dt class="text-muted-foreground">方案</dt><dd class="font-mono">{{ data.scope.plan_key }} · v{{ data.scope.plan_version }}</dd></div>
            <div><dt class="text-muted-foreground">模型（期望标准模型）</dt><dd class="font-mono break-all">{{ data.scope.model }}</dd></div>
            <div><dt class="text-muted-foreground">测项</dt><dd>{{ checkKindLabel(data.scope.check_kind) }}</dd></div>
            <div><dt class="text-muted-foreground">证据来源</dt><dd>{{ sourceCopy(data.scope.source).text }}</dd></div>
            <div><dt class="text-muted-foreground">执行器版本</dt><dd class="font-mono break-all">{{ data.scope.executor_version }}</dd></div>
            <div><dt class="text-muted-foreground">测项版本</dt><dd class="font-mono break-all">{{ data.scope.check_version }}</dd></div>
            <div><dt class="text-muted-foreground">题库版本</dt><dd class="font-mono break-all">{{ data.scope.sample_bank_version }}</dd></div>
            <div><dt class="text-muted-foreground">映射版本</dt><dd class="font-mono break-all">{{ data.scope.mapping_version }}</dd></div>
            <div><dt class="text-muted-foreground">时间窗口（左闭右开，按记录时间分桶）</dt><dd class="font-mono tabular-nums break-all">{{ data.scope.from }} 至 {{ data.scope.until }}</dd></div>
            <div><dt class="text-muted-foreground">时区</dt><dd>{{ timezoneOption(data.scope.timezone).label }}</dd></div>
          </dl>
          <p class="mt-2 text-[11px] text-muted-foreground">
            低样本阈值（服务端）：完成轮次不足 {{ data.thresholds.completed_rounds }} 轮、或计时成功样本不足 {{ data.thresholds.timed_success_samples }} 个时标「样本少」，不参加区间排行。
            「覆盖」只表示本次窗口内最多 {{ formatInt(data.coverage.maximum_rounds) }} 轮候选已全部处理，不代表全部历史；
            无记录显示「—」且趋势断线，真实的 0 会保留。
          </p>
        </details>
      </template>
    </template>
  </section>
</template>
