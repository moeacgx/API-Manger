<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { EyeOff, FileText, LoaderCircle, TriangleAlert } from '@lucide/vue'
import { isVisibleEvidence, type CheckKind, type EvidenceItem, type Source } from '@/api/quality'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { evidenceWindowError, type EvidenceState } from '@/composables/useQuality'
import { formatTimestamp } from '@/lib/catalog-format'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import {
  checkKindLabel,
  formatInt,
  formatPercent,
  outcomeCopy,
  sourceCopy,
} from '@/lib/quality-format'
import EvidenceDrawer from './EvidenceDrawer.vue'
import EvidenceTrend from './EvidenceTrend.vue'

// 证据：真正分页的只读端点。
// 时间窗左闭右开；分页按记录顺序由早到晚，加载更多得到的是更晚的记录。
// 当前查询只是页面数据，趋势不声称覆盖完整历史。

const props = defineProps<{
  state: EvidenceState
  lineNames: Record<string, string>
}>()

const emit = defineEmits<{
  apply: [{ from: string | null; until: string | null; source: Source | null }]
  clear: []
  'load-more': []
  refresh: []
  open: [item: EvidenceItem]
}>()

const SOURCE_OPTIONS: { value: Source | null; label: string }[] = [
  { value: null, label: '全部来源' },
  { value: 'authorized_trial', label: '正式实测' },
  { value: 'protocol_fixture', label: '协议夹具' },
  { value: 'simulation', label: '模拟' },
]

const fromLocal = ref('')
const untilLocal = ref('')
const sourceDraft = ref<Source | null>(null)
const selected = ref<EvidenceItem | null>(null)
/** 测试类型筛选：只作用于已加载证据，按照该测项自己的结果统计，不与其它测项合并。 */
const kindFilter = ref<CheckKind | 'all'>('all')

watch(
  () => props.state.key,
  () => {
    fromLocal.value = ''
    untilLocal.value = ''
    sourceDraft.value = null
    selected.value = null
    kindFilter.value = 'all'
  },
)

function toIso(local: string): string | null {
  if (!local) return null
  const ms = Date.parse(local)
  if (Number.isNaN(ms)) return null
  return new Date(ms).toISOString()
}

const fromIso = computed(() => toIso(fromLocal.value))
const untilIso = computed(() => toIso(untilLocal.value))

const windowError = computed(() => {
  if (fromLocal.value && fromIso.value === null) return '开始时间无法识别'
  if (untilLocal.value && untilIso.value === null) return '结束时间无法识别'
  return evidenceWindowError(fromIso.value, untilIso.value)
})

const filtersActive = computed(() => {
  const filters = props.state.filters
  return Boolean(filters.from || filters.until || filters.source)
})

const appliedSummary = computed(() => {
  const filters = props.state.filters
  const parts: string[] = [filters.source ? sourceCopy(filters.source).text : '全部来源']
  if (filters.from || filters.until) {
    parts.push(
      `${filters.from ? formatTimestamp(filters.from) : '不限'} 至 ${
        filters.until ? formatTimestamp(filters.until) : '不限'
      }`,
    )
  }
  return parts.join(' · ')
})

function lineLabel(item: EvidenceItem): string {
  return props.lineNames[item.line_id] ?? item.snapshot?.binding.request_model ?? item.line_id
}

/** 后端对越界历史回执不给来源和证据；这里不推断，也不显示为正式或夹具。 */
const hiddenCount = computed(
  () => props.state.items.filter((item) => !isVisibleEvidence(item)).length,
)

/** 已加载证据里实际出现过的测项；未出现的类型不显示，避免空页签。 */
const presentKinds = computed(() => {
  const seen = new Set<CheckKind>()
  const order: CheckKind[] = []
  for (const item of props.state.items) {
    if (!isVisibleEvidence(item)) continue
    for (const check of item.evidence.checks) {
      if (!seen.has(check.kind)) {
        seen.add(check.kind)
        order.push(check.kind)
      }
    }
  }
  return order
})

/** 选中某个测项时，一行证据只有在含该测项时才计入；全部时保持原列表。 */
const visibleRows = computed(() => {
  if (kindFilter.value === 'all') return props.state.items
  return props.state.items.filter(
    (item) =>
      isVisibleEvidence(item) && item.evidence.checks.some((check) => check.kind === kindFilter.value),
  )
})

function checkOf(item: EvidenceItem) {
  if (kindFilter.value === 'all' || !isVisibleEvidence(item)) return null
  return item.evidence.checks.find((check) => check.kind === kindFilter.value) ?? null
}

/** 该测项的通过率只取完成样本（passed / failed）；证据不足、不适用、未配置单列，不进分母。 */
const kindStats = computed(() => {
  if (kindFilter.value === 'all') return null
  let passed = 0
  let failed = 0
  let other = 0
  let samples = 0
  for (const item of visibleRows.value) {
    const check = checkOf(item)
    if (!check) continue
    samples += check.statistics.attempted
    if (check.outcome === 'passed') passed += 1
    else if (check.outcome === 'failed') failed += 1
    else other += 1
  }
  const done = passed + failed
  return { passed, failed, other, samples, done, rate: done === 0 ? null : passed / done }
})

/** 选中测项时，行内展示的是该测项自己的结果，而不是整轮结论。 */
function rowOutcome(item: EvidenceItem) {
  const check = checkOf(item)
  return check ? check.outcome : isVisibleEvidence(item) ? item.outcome : 'insufficient_evidence'
}

const kindLabel = computed(() =>
  kindFilter.value === 'all' ? '全部' : checkKindLabel(kindFilter.value),
)

function rowChecksPassed(item: EvidenceItem): string {
  const check = checkOf(item)
  if (check) return `${check.statistics.successful} / ${check.statistics.attempted}`
  if (!isVisibleEvidence(item)) return '—'
  const checks = item.evidence.checks ?? []
  const passed = checks.filter((entry) => entry.outcome === 'passed').length
  return `${passed} / ${checks.length}`
}

function rowRequests(item: EvidenceItem): string {
  if (kindFilter.value !== 'all') {
    const check = checkOf(item)
    return check ? formatInt(check.statistics.attempted) : '—'
  }
  return isVisibleEvidence(item) ? formatInt(item.evidence.requests_used) : '—'
}

function apply() {
  if (windowError.value) return
  emit('apply', {
    from: fromIso.value,
    until: untilIso.value,
    source: sourceDraft.value,
  })
}

function clearFilters() {
  fromLocal.value = ''
  untilLocal.value = ''
  sourceDraft.value = null
  emit('clear')
}

function retry() {
  if (props.state.items.length > 0 && props.state.hasMore) emit('load-more')
  else emit('refresh')
}

function errorCopy() {
  return describeQualityError(props.state.error)
}
</script>

<template>
  <section aria-labelledby="evidence-heading" class="space-y-4 border-t pt-6">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
      <h2 id="evidence-heading" class="text-lg font-semibold">证据</h2>
      <p class="text-xs text-muted-foreground">
        已加载 {{ state.items.length }} 条 · {{ appliedSummary }}
      </p>
    </div>

    <div class="grid gap-3 rounded-lg border bg-card p-3 sm:grid-cols-2">
      <div class="grid gap-1">
        <Label for="quality-evidence-from">开始时间（可选）</Label>
        <Input id="quality-evidence-from" v-model="fromLocal" type="datetime-local" />
      </div>
      <div class="grid gap-1">
        <Label for="quality-evidence-until">结束时间（可选）</Label>
        <Input id="quality-evidence-until" v-model="untilLocal" type="datetime-local" />
      </div>
      <div class="sm:col-span-2">
        <p class="text-sm font-medium">来源</p>
        <div role="group" aria-label="按来源筛选" class="mt-1 flex flex-wrap gap-1">
          <button
            v-for="option in SOURCE_OPTIONS"
            :key="option.label"
            type="button"
            class="min-h-9 rounded-md border px-2.5 text-xs font-medium transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            :class="
              sourceDraft === option.value
                ? 'border-primary bg-primary text-primary-foreground'
                : 'border-input bg-card text-foreground hover:bg-accent'
            "
            :aria-pressed="sourceDraft === option.value"
            @click="sourceDraft = option.value"
          >
            {{ option.label }}
          </button>
        </div>
      </div>
      <p v-if="windowError" class="text-xs text-danger sm:col-span-2">{{ windowError }}</p>
      <p v-else class="text-xs text-muted-foreground sm:col-span-2">
        时间窗左闭右开；最长 366 天。留空表示不限。
      </p>
      <div class="flex flex-wrap gap-2 sm:col-span-2">
        <Button size="sm" :disabled="Boolean(windowError) || state.phase === 'loading'" @click="apply">
          应用筛选
        </Button>
        <Button size="sm" variant="ghost" @click="clearFilters">清除筛选</Button>
        <Button
          size="sm"
          variant="ghost"
          :disabled="state.phase === 'loading'"
          @click="emit('refresh')"
        >
          刷新
        </Button>
      </div>
    </div>

    <div
      v-if="state.phase === 'loading' && state.items.length === 0"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-3 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取证据…
    </div>

    <Alert v-else-if="state.phase === 'error' && state.items.length === 0" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isQualityRetryable(state.error)" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('refresh')">重试</Button>
        </div>
      </div>
    </Alert>

    <div
      v-else-if="state.items.length === 0"
      class="rounded-lg border border-dashed bg-card p-6 text-center"
    >
      <FileText class="mx-auto size-6 text-muted-foreground" aria-hidden="true" />
      <p class="mt-2 font-medium">当前没有证据</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        <template v-if="filtersActive">
          当前筛选没有命中证据；清除筛选后再看。
        </template>
        <template v-else>
          执行被阻止时不会产生轮次；夹具或模拟来源会在证据上明确标注，不会显示为正式实测。
        </template>
      </p>
      <Button v-if="filtersActive" variant="outline" class="mt-4" @click="clearFilters">
        清除筛选
      </Button>
    </div>

    <template v-else>
      <!-- 测试类型页签：按测项分开统计，不跨类型合并通过率。 -->
      <div
        v-if="presentKinds.length > 0"
        class="flex flex-wrap items-center gap-x-3 gap-y-1.5 border-b pb-1"
        role="tablist"
        aria-label="测试类型"
      >
        <button
          type="button"
          role="tab"
          :aria-selected="kindFilter === 'all'"
          class="rounded-t-md px-2 py-1.5 text-[13px] font-medium transition-colors"
          :class="kindFilter === 'all' ? 'border-b-2 border-primary text-foreground' : 'text-muted-foreground hover:text-foreground'"
          @click="kindFilter = 'all'"
        >
          全部
          <span class="ml-1 text-[10px] text-muted-foreground tabular-nums">{{ state.items.length }}</span>
        </button>
        <button
          v-for="kind in presentKinds"
          :key="kind"
          type="button"
          role="tab"
          :aria-selected="kindFilter === kind"
          class="rounded-t-md px-2 py-1.5 text-[13px] font-medium transition-colors"
          :class="kindFilter === kind ? 'border-b-2 border-primary text-foreground' : 'text-muted-foreground hover:text-foreground'"
          @click="kindFilter = kind"
        >
          {{ checkKindLabel(kind) }}
          <span class="ml-1 text-[10px] text-muted-foreground tabular-nums">
            {{ state.items.filter((item) => isVisibleEvidence(item) && item.evidence.checks.some((check) => check.kind === kind)).length }}
          </span>
        </button>
      </div>

      <div v-if="kindStats" class="flex flex-wrap items-baseline gap-x-5 gap-y-1 rounded-lg border bg-card px-3 py-2 text-sm">
        <span class="text-xs text-muted-foreground">{{ kindLabel }} · 已加载记录</span>
        <span class="tabular-nums text-xl font-semibold">{{ kindStats.rate === null ? '—' : formatPercent(kindStats.passed, kindStats.done) }}</span>
        <span class="text-xs text-muted-foreground">通过 {{ kindStats.passed }} / 完成 {{ kindStats.done }}</span>
        <span class="text-xs text-muted-foreground">样本 {{ formatInt(kindStats.samples) }} 次</span>
        <span v-if="kindStats.other > 0" class="text-xs text-warning">证据不足/不适用 {{ kindStats.other }} 条，不计入</span>
      </div>

      <Alert v-if="state.error" variant="destructive">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ errorCopy().title }}</AlertTitle>
          <AlertDescription>
            已显示上次成功读取的证据。
            <div v-if="isQualityRetryable(state.error)" class="mt-2">
              <Button variant="outline" size="sm" @click="retry">重试</Button>
            </div>
          </AlertDescription>
        </div>
      </Alert>

      <p
        v-if="hiddenCount > 0"
        class="rounded-md border border-dashed bg-muted/30 p-2 text-xs text-muted-foreground"
        data-testid="hidden-evidence-note"
      >
        本页有 {{ hiddenCount }} 条记录无可展示证据（服务端未返回来源、快照与证据，例如当前账号对该历史版本不再有范围）。
        它们保留在列表和分页里，但不计入下方趋势与统计。
      </p>

      <p
        v-if="kindFilter !== 'all' && visibleRows.length === 0"
        class="rounded-lg border border-dashed bg-card px-3 py-5 text-center text-sm text-muted-foreground"
        data-state="kind-empty"
      >
        已加载证据里没有「{{ kindLabel }}」记录。切到「全部」或加载更多后重试；这不等于该测项通过或零样本。
      </p>

      <EvidenceTrend v-if="kindFilter === 'all'" :items="state.items" :has-more="state.hasMore" />

      <div v-if="kindFilter === 'all' || visibleRows.length > 0" class="overflow-x-auto rounded-lg border bg-card">
        <table data-testid="evidence-table" class="hidden w-full min-w-[52rem] border-collapse text-sm md:table">
          <caption class="sr-only">
            逐轮证据：每行一轮；打开详情查看测项版本、样本覆盖、脱敏原因与时间。
          </caption>
          <thead>
            <tr class="border-b bg-muted/60 text-left text-xs text-muted-foreground">
              <th scope="col" class="px-3 py-2 font-medium">记录时间</th>
              <th scope="col" class="px-3 py-2 font-medium">轮次</th>
              <th scope="col" class="px-3 py-2 font-medium">来源</th>
              <th scope="col" class="px-3 py-2 font-medium">线路</th>
              <th scope="col" class="px-3 py-2 font-medium">{{ kindFilter === 'all' ? '结果' : `${kindLabel} 结果` }}</th>
              <th scope="col" class="px-3 py-2 font-medium">样本/测项</th>
              <th scope="col" class="px-3 py-2 font-medium">请求</th>
              <th scope="col" class="px-3 py-2 font-medium">操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in visibleRows" :key="item.id" class="border-b last:border-b-0">
              <td class="px-3 py-2 text-xs whitespace-nowrap tabular-nums">
                {{ formatTimestamp(item.recorded_at) }}
              </td>
              <td class="px-3 py-2 text-xs tabular-nums">第 {{ item.round }} 轮</td>
              <td class="px-3 py-2">
                <Badge
                  v-if="item.source !== null"
                  :variant="sourceCopy(item.source).tone"
                  class="px-2 py-0 text-xs"
                >
                  <component :is="sourceCopy(item.source).icon" aria-hidden="true" />
                  {{ sourceCopy(item.source).text }}
                </Badge>
                <Badge v-else variant="neutral" class="px-2 py-0 text-xs">
                  <EyeOff aria-hidden="true" />
                  无可展示证据
                </Badge>
              </td>
              <td class="px-3 py-2 text-xs">
                <p>{{ lineLabel(item) }}</p>
                <p class="font-mono break-all text-muted-foreground">{{ item.line_id }}</p>
              </td>
              <td class="px-3 py-2">
                <Badge :variant="outcomeCopy(rowOutcome(item)).tone" class="px-2 py-0 text-xs">
                  <component :is="outcomeCopy(rowOutcome(item)).icon" aria-hidden="true" />
                  {{ outcomeCopy(rowOutcome(item)).text }}
                </Badge>
              </td>
              <td class="px-3 py-2 text-xs tabular-nums">{{ rowChecksPassed(item) }}</td>
              <td class="px-3 py-2 text-xs tabular-nums">{{ rowRequests(item) }}</td>
              <td class="px-3 py-2">
                <Button variant="ghost" size="sm" @click="selected = item">详情</Button>
              </td>
            </tr>
          </tbody>
        </table>

        <!-- 窄屏：一行证据一张可读卡片。 -->
        <ul class="divide-y md:hidden" data-testid="evidence-list">
          <li v-for="item in visibleRows" :key="item.id" class="p-3">
            <div class="flex items-start justify-between gap-2">
              <div class="min-w-0">
                <p class="text-sm font-medium">第 {{ item.round }} 轮 · {{ lineLabel(item) }}</p>
                <p class="text-xs text-muted-foreground tabular-nums">
                  {{ formatTimestamp(item.recorded_at) }}
                </p>
              </div>
              <Badge :variant="outcomeCopy(rowOutcome(item)).tone" class="shrink-0">
                <component :is="outcomeCopy(rowOutcome(item)).icon" aria-hidden="true" />
                {{ outcomeCopy(rowOutcome(item)).text }}
              </Badge>
            </div>
            <div class="mt-1.5 flex flex-wrap items-center gap-1.5">
              <Badge
                v-if="item.source !== null"
                :variant="sourceCopy(item.source).tone"
                class="px-2 py-0 text-xs"
              >
                <component :is="sourceCopy(item.source).icon" aria-hidden="true" />
                {{ sourceCopy(item.source).text }}
              </Badge>
              <Badge v-else variant="neutral" class="px-2 py-0 text-xs">
                <EyeOff aria-hidden="true" />
                无可展示证据
              </Badge>
              <span class="text-xs text-muted-foreground tabular-nums">
                样本 {{ rowChecksPassed(item) }} · 请求 {{ rowRequests(item) }}
              </span>
            </div>
            <Button variant="outline" size="sm" class="mt-2" @click="selected = item">
              查看证据
            </Button>
          </li>
        </ul>
      </div>

      <div class="flex flex-wrap items-center gap-3">
        <Button
          v-if="state.hasMore"
          variant="outline"
          size="sm"
          :disabled="state.loadingMore"
          @click="emit('load-more')"
        >
          {{ state.loadingMore ? '加载中…' : '加载更晚的证据' }}
        </Button>
        <p class="text-xs text-muted-foreground">
          证据按记录顺序由早到晚分页；这里加载的是更晚的记录。
          <template v-if="state.hasMore">还有未加载的证据。</template>
        </p>
      </div>
    </template>

    <EvidenceDrawer
      :item="selected"
      :line-name="selected ? lineNames[selected.line_id] ?? null : null"
      @close="selected = null"
    />
  </section>
</template>
