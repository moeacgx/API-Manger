<script setup lang="ts">
import { computed, ref } from 'vue'
import {
  Activity,
  BadgeCheck,
  ChevronDown,
  ChevronRight,
  Database,
  FileText,
  Info,
  ListChecks,
  ShieldAlert,
  ShieldQuestion,
  TriangleAlert,
} from '@lucide/vue'
import type {
  FinanceComponent,
  FinanceDetail,
  FinanceRequestResult,
  FinanceTargetChoice,
} from '@/api/finance'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  adviceKindCopy,
  componentLabel,
  coverageCopy,
  formatKnownAmount,
  formatRecordCoverage,
  formatRecordedAt,
  formatWindow,
  hasUnknownTotals,
  isPartialEvidence,
  multiplierStateCopy,
  provenanceCopy,
  stateCopy,
  suggestionKindCopy,
  unitLabel,
} from './format'

// 单个目标的只读财务详情：已知小计与完整总额分开，未知不补零；
// 不做跨目标/跨币种聚合，不把观察指标当账单，不把合成样本当生产损益。

const props = defineProps<{
  detail: FinanceDetail
  choice: FinanceTargetChoice | null
}>()

const MAX_RENDERED = 200

const report = computed(() => props.detail.report)
const state = computed(() => stateCopy(props.detail.state))
const provenance = computed(() => provenanceCopy(props.detail.provenance))
const partial = computed(() => isPartialEvidence(props.detail))
// 只有服务端封窗、状态完整、且没有任何请求覆盖异常时，完整总额/毛利/倍率才可显示。
const trusted = computed(
  () =>
    !partial.value &&
    requests.value.every(
      (row) => row.coverage === 'complete' || row.coverage === 'no_billable_attempts',
    ),
)
const synthetic = computed(() => props.detail.provenance === 'synthetic')
const noRecords = computed(() => props.detail.state === 'NoRecords' || report.value === null)
const totals = computed(() => {
  const value = report.value
  if (!value) return []
  return [
    { key: 'revenue', label: '收入（最终请求金额）', total: value.revenue },
    { key: 'actual', label: '实际成本', total: value.actual_cost },
    { key: 'estimated', label: '预计成本（规则费率）', total: value.estimated_cost },
    { key: 'reconciled', label: '已对账成本', total: value.reconciled_cost },
  ]
})
const grossProfit = computed(() => report.value?.gross_profit ?? null)
const grossMargin = computed(() => report.value?.gross_margin ?? null)
const multiplierInfo = computed(() => {
  const value = report.value?.multiplier
  if (!value) return null
  return {
    value: value.value,
    state: multiplierStateCopy(value.state),
    numerator: value.numerator,
    denominator: value.denominator,
    included: value.included_requests,
    eligible: value.eligible_requests,
    minimum: value.minimum_samples,
    coverage: value.coverage,
    realCoverage: value.real_coverage,
    benchmark: `${value.benchmark_version.id} r${value.benchmark_version.revision}`,
    provenance: provenanceCopy(value.provenance),
    currency: value.currency,
  }
})
const requests = computed(() => report.value?.requests ?? [])
const visibleRequests = computed(() => requests.value.slice(0, MAX_RENDERED))
const requestsTruncated = computed(() => requests.value.length > visibleRequests.value.length)
const issues = computed(() => report.value?.issues ?? [])
const conversions = computed(() => report.value?.conversions ?? [])
const advice = computed(() => report.value?.advice ?? [])
const evidence = computed(() => props.detail.evidence)
const visibleEvidence = computed(() => evidence.value.slice(0, MAX_RENDERED))
const suggestions = computed(() => props.detail.suggestions)

const requestsOpen = ref(false)
const evidenceOpen = ref(false)
const issuesOpen = ref(false)
const conversionsOpen = ref(false)

interface ComponentEntry {
  component: FinanceComponent
  label: string
  amount: string
}

function componentsOf(result: FinanceRequestResult, kind: 'actual' | 'estimated'): ComponentEntry[] {
  const map = kind === 'actual' ? result.actual_components : result.estimated_components
  return Object.entries(map)
    .filter((entry): entry is [FinanceComponent, string] => typeof entry[1] === 'string')
    .map(([component, amount]) => ({ component, label: componentLabel(component), amount }))
}

function scopeWindowText(): string {
  return formatWindow(props.detail.basis.scope.window)
}
</script>

<template>
  <section
    class="space-y-4 rounded-lg border bg-card p-4"
    :aria-labelledby="`finance-detail-${detail.target}`"
    data-testid="finance-detail"
  >
    <header class="space-y-2">
      <div class="flex flex-wrap items-start justify-between gap-2">
        <div class="min-w-0">
          <h4 :id="`finance-detail-${detail.target}`" class="flex flex-wrap items-center gap-2 text-base font-semibold">
            <Database class="size-4 shrink-0" aria-hidden="true" />
            <span class="break-words">{{ choice?.requested_model_label ?? detail.basis.scope.model }}</span>
            <span v-if="choice" class="text-sm font-normal text-muted-foreground">
              {{ choice.instance_label }} · {{ choice.group_label }}
            </span>
          </h4>
          <p class="mt-1 font-mono text-xs break-all text-muted-foreground">{{ detail.target }}</p>
        </div>
        <div class="flex flex-wrap gap-1.5">
          <Badge :variant="state.tone">{{ state.text }}</Badge>
          <Badge :variant="provenance.tone">{{ provenance.text }}</Badge>
          <Badge :variant="detail.scope_complete ? 'success' : 'warning'">
            {{ detail.scope_complete ? '完整封窗' : '未完整封窗' }}
          </Badge>
        </div>
      </div>
    </header>

    <Alert v-if="noRecords" data-testid="finance-no-records">
      <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>没有记录</AlertTitle>
        <AlertDescription>
          服务端没有为这个目标返回任何财务记录；不虚构零成本或零收入。证据不足时保持为空，而不是补 0。
        </AlertDescription>
      </div>
    </Alert>

    <Alert v-else-if="partial" variant="warning" data-testid="finance-partial">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>证据不完整、未封窗或存在未结算项：只显示已知小计</AlertTitle>
        <AlertDescription>
          完整总额、毛利、毛利率与实付倍率保持未知；请求级已知证据可以查看，但不构成总体完整性。
          合成数据永远不代表生产损益。
        </AlertDescription>
      </div>
    </Alert>

    <template v-if="totals.length > 0">
      <dl class="grid gap-3 sm:grid-cols-2" data-testid="finance-totals">
        <div v-for="row in totals" :key="row.key" class="rounded-md border p-3">
          <dt class="text-xs font-medium text-muted-foreground">{{ row.label }}</dt>
          <dd class="mt-1 space-y-1">
            <p class="text-lg font-semibold tabular-nums break-all">
              {{ formatKnownAmount(row.total.known_amount) }}
              <span class="ml-1 text-xs font-normal text-muted-foreground">已知小计</span>
            </p>
            <p class="text-xs text-muted-foreground">
              {{ formatRecordCoverage(row.total.known_records, row.total.expected_records) }}
            </p>
            <p v-if="row.total.total !== null && trusted" class="text-xs tabular-nums break-all">
              完整总额 <span class="font-medium">{{ row.total.total }}</span>
              <span v-if="synthetic" class="text-warning">（合成样本，非生产损益）</span>
            </p>
            <p v-else class="text-xs font-medium text-warning">完整总额未知（不是 0）</p>
          </dd>
        </div>
      </dl>

      <dl class="grid gap-3 sm:grid-cols-2">
        <div class="rounded-md border p-3">
          <dt class="text-xs font-medium text-muted-foreground">毛利</dt>
          <dd v-if="grossProfit !== null && trusted" class="mt-1 text-lg font-semibold tabular-nums break-all">
            {{ grossProfit }}
          </dd>
          <dd v-else class="mt-1 text-sm font-medium text-warning">未知（未封窗或证据不完整）</dd>
        </div>
        <div class="rounded-md border p-3">
          <dt class="text-xs font-medium text-muted-foreground">毛利率（比例，非百分比）</dt>
          <dd v-if="grossMargin !== null && trusted" class="mt-1 text-lg font-semibold tabular-nums break-all">
            {{ grossMargin }}
          </dd>
          <dd v-else class="mt-1 text-sm font-medium text-warning">未知（零收入不计算毛利率）</dd>
        </div>
      </dl>

      <div v-if="multiplierInfo" class="rounded-md border p-3" data-testid="finance-multiplier">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <p class="flex items-center gap-1.5 text-sm font-semibold">
            <ListChecks class="size-4" aria-hidden="true" />
            基准成本倍率（实际成本 / 基准成本）
          </p>
          <Badge :variant="multiplierInfo.value !== null && trusted ? 'success' : 'warning'">
            {{ multiplierInfo.state }}
          </Badge>
        </div>
        <p v-if="multiplierInfo.value !== null && trusted" class="mt-1 text-lg font-semibold tabular-nums break-all">
          {{ multiplierInfo.value }}
          <span class="text-xs font-normal text-muted-foreground">× {{ multiplierInfo.currency }}</span>
        </p>
        <p v-else class="mt-1 text-sm font-medium text-warning">倍率不可用（不是付费倍率，也不是 0）</p>
        <dl class="mt-2 grid gap-1 text-xs sm:grid-cols-2">
          <div>
            <dt class="text-muted-foreground">分子 / 分母</dt>
            <dd class="tabular-nums break-all">{{ multiplierInfo.numerator }} / {{ multiplierInfo.denominator }}</dd>
          </div>
          <div>
            <dt class="text-muted-foreground">纳入 / 合格请求</dt>
            <dd class="tabular-nums">{{ multiplierInfo.included }} / {{ multiplierInfo.eligible }}（最低样本 {{ multiplierInfo.minimum }}）</dd>
          </div>
          <div>
            <dt class="text-muted-foreground">覆盖 / 真实覆盖</dt>
            <dd class="tabular-nums break-all">
              {{ multiplierInfo.coverage ?? '未知' }} / {{ multiplierInfo.realCoverage ?? (synthetic ? '合成数据无真实覆盖' : '未知') }}
            </dd>
          </div>
          <div>
            <dt class="text-muted-foreground">基准规则版本</dt>
            <dd class="font-mono break-all">{{ multiplierInfo.benchmark }}</dd>
          </div>
        </dl>
        <p class="mt-2 text-xs text-muted-foreground">
          倍率按同一组可归因尝试累计（实际 / 基准），不是标称倍率算术平均；分母为零、样本不足或任一请求缺核对时不给值。
        </p>
      </div>
    </template>

    <p v-else class="text-sm text-muted-foreground">没有 report（NoRecords）；不显示零成本或零收入。</p>

    <section class="rounded-md border p-3" :aria-labelledby="`finance-basis-${detail.target}`">
      <h5 :id="`finance-basis-${detail.target}`" class="flex items-center gap-1.5 text-sm font-semibold">
        <FileText class="size-4" aria-hidden="true" />
        口径与时效
      </h5>
      <dl class="mt-2 grid gap-1.5 text-xs sm:grid-cols-2">
        <div>
          <dt class="text-muted-foreground">实例 / 渠道 / 分组</dt>
          <dd class="break-all font-mono">
            {{ detail.basis.scope.instance_id }} · {{ detail.basis.scope.channel_id }} · {{ detail.basis.scope.group_id }}
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">请求模型 / 上游模型 / 用途</dt>
          <dd class="break-all">
            {{ detail.basis.scope.model }} / {{ detail.basis.upstream_model }} / {{ detail.basis.scope.purpose }}
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">计费单位 / 币种</dt>
          <dd>{{ unitLabel(detail.basis.scope.unit) }} · {{ detail.basis.currency }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">比较窗口（左闭右开）</dt>
          <dd class="break-all">{{ scopeWindowText() }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">授权 revision / 来源性质</dt>
          <dd>{{ detail.authorization_revision }} · {{ provenance.text }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">as_of / 更新时间</dt>
          <dd>{{ formatRecordedAt(detail.as_of) }} / {{ formatRecordedAt(detail.updated_at) }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">冻结时间 / 水位</dt>
          <dd>{{ formatRecordedAt(detail.frozen_at) }} / {{ formatRecordedAt(detail.watermark) }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">覆盖状态</dt>
          <dd>{{ detail.scope_complete ? '完整封窗' : '未完整封窗（水位不是原生封窗证明）' }}</dd>
        </div>
      </dl>
    </section>

    <section class="rounded-md border" :aria-labelledby="`finance-requests-${detail.target}`">
      <div class="flex flex-wrap items-center justify-between gap-2 p-3">
        <h5 :id="`finance-requests-${detail.target}`" class="flex items-center gap-1.5 text-sm font-semibold">
          <ListChecks class="size-4" aria-hidden="true" />
          逐请求已知成本与贡献
        </h5>
        <span class="text-xs text-muted-foreground">{{ requests.length }} 条</span>
        <Button
          variant="ghost"
          size="sm"
          :aria-expanded="requestsOpen"
          :aria-controls="`finance-requests-body-${detail.target}`"
          @click="requestsOpen = !requestsOpen"
        >
          <ChevronDown v-if="requestsOpen" aria-hidden="true" />
          <ChevronRight v-else aria-hidden="true" />
          {{ requestsOpen ? '收起' : '展开' }}
        </Button>
      </div>
      <div v-if="requestsOpen" :id="`finance-requests-body-${detail.target}`" class="space-y-2 border-t p-3">
        <p v-if="requests.length === 0" class="text-sm text-muted-foreground">没有请求级记录。</p>
        <ul v-else class="space-y-2">
          <li
            v-for="result in visibleRequests"
            :key="`${result.evidence.side}:${result.evidence.source}:${result.evidence.record_id}`"
            class="rounded-md border p-2.5"
            data-testid="finance-request-row"
          >
            <div class="flex flex-wrap items-center justify-between gap-2">
              <span class="font-mono text-xs break-all">{{ result.evidence.record_id }}</span>
              <Badge :variant="coverageCopy(result.coverage).tone">{{ coverageCopy(result.coverage).text }}</Badge>
            </div>
            <dl class="mt-1.5 grid gap-1 text-xs sm:grid-cols-2 lg:grid-cols-3">
              <div>
                <dt class="text-muted-foreground">尝试 / 预期</dt>
                <dd class="tabular-nums">{{ result.attempts }} / {{ result.expected_attempts ?? '未知' }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">覆盖比例</dt>
                <dd class="tabular-nums break-all">{{ result.coverage_ratio ?? '未知' }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">已知实际 / 已对账</dt>
                <dd class="tabular-nums break-all">
                  {{ formatKnownAmount(result.actual_known_cost) }} / {{ formatKnownAmount(result.reconciled_known_cost) }}
                </dd>
              </div>
              <div>
                <dt class="text-muted-foreground">收入 / 实际 / 预计</dt>
                <dd class="tabular-nums break-all">
                  {{ formatKnownAmount(result.revenue) }} / {{ formatKnownAmount(result.actual_cost) }} / {{ formatKnownAmount(result.estimated_cost) }}
                </dd>
              </div>
              <div>
                <dt class="text-muted-foreground">已对账 / 基准</dt>
                <dd class="tabular-nums break-all">
                  {{ formatKnownAmount(result.reconciled_cost) }} / {{ formatKnownAmount(result.reference_cost) }}
                </dd>
              </div>
              <div>
                <dt class="text-muted-foreground">毛利 / 毛利率 / 账单证据</dt>
                <dd class="tabular-nums break-all">
                  {{ formatKnownAmount(result.gross_profit) }} / {{ formatKnownAmount(result.gross_margin) }} / {{ result.bill_evidence.length }} 条
                </dd>
              </div>
            </dl>
            <div class="mt-1.5 space-y-1 text-xs">
              <p class="text-muted-foreground">已计成本组件（仅服务端给出的项，缓存读/写与失败重试不补零）</p>
              <p v-if="componentsOf(result, 'actual').length === 0" class="text-muted-foreground">未提供组件明细。</p>
              <div v-else class="flex flex-wrap gap-1.5" data-testid="finance-components">
                <span
                  v-for="entry in componentsOf(result, 'actual')"
                  :key="entry.component"
                  class="inline-flex items-center gap-1 rounded border bg-muted px-1.5 py-0.5"
                >
                  {{ entry.label }} <span class="tabular-nums font-medium">{{ entry.amount }}</span>
                </span>
              </div>
              <p class="text-muted-foreground">预计成本组件</p>
              <p v-if="componentsOf(result, 'estimated').length === 0" class="text-muted-foreground">未提供组件明细。</p>
              <div v-else class="flex flex-wrap gap-1.5">
                <span
                  v-for="entry in componentsOf(result, 'estimated')"
                  :key="`e-${entry.component}`"
                  class="inline-flex items-center gap-1 rounded border bg-muted px-1.5 py-0.5"
                >
                  {{ entry.label }} <span class="tabular-nums font-medium">{{ entry.amount }}</span>
                </span>
              </div>
            </div>
          </li>
        </ul>
        <p v-if="requestsTruncated" class="text-xs text-warning">
          共 {{ requests.length }} 条，界面只渲染前 {{ MAX_RENDERED }} 条；未渲染的行不是零，完整数据仍以服务端为准。
        </p>
      </div>
    </section>

    <section class="rounded-md border" :aria-labelledby="`finance-evidence-${detail.target}`">
      <div class="flex flex-wrap items-center justify-between gap-2 p-3">
        <h5 :id="`finance-evidence-${detail.target}`" class="flex items-center gap-1.5 text-sm font-semibold">
          <Database class="size-4" aria-hidden="true" />
          可回查证据
        </h5>
        <span class="text-xs text-muted-foreground">{{ evidence.length }} 条</span>
        <Button
          variant="ghost"
          size="sm"
          :aria-expanded="evidenceOpen"
          :aria-controls="`finance-evidence-body-${detail.target}`"
          @click="evidenceOpen = !evidenceOpen"
        >
          <ChevronDown v-if="evidenceOpen" aria-hidden="true" />
          <ChevronRight v-else aria-hidden="true" />
          {{ evidenceOpen ? '收起' : '展开' }}
        </Button>
      </div>
      <div v-if="evidenceOpen" :id="`finance-evidence-body-${detail.target}`" class="border-t p-3">
        <p class="text-xs text-muted-foreground">
          只保留稳定来源、实例、代数、side 与记录键；不返回账单原文、上游响应、密钥、用户或提示词。
        </p>
        <ul v-if="visibleEvidence.length > 0" class="mt-2 space-y-1">
          <li
            v-for="entry in visibleEvidence"
            :key="`${entry.side}:${entry.source}:${entry.instance_id}:${entry.binding_generation}:${entry.record_id}`"
            class="font-mono text-xs break-all text-muted-foreground"
          >
            {{ entry.side }} · {{ entry.source }} · {{ entry.instance_id }} · g{{ entry.binding_generation }} · {{ entry.record_id }}
          </li>
        </ul>
        <p v-else class="mt-2 text-sm text-muted-foreground">没有可回查证据。</p>
        <p v-if="evidence.length > visibleEvidence.length" class="mt-2 text-xs text-warning">
          共 {{ evidence.length }} 条，界面只渲染前 {{ MAX_RENDERED }} 条。
        </p>
      </div>
    </section>

    <div class="grid gap-3 lg:grid-cols-2">
      <section v-if="issues.length > 0" class="rounded-md border p-3">
        <button
          type="button"
          class="flex w-full items-center justify-between gap-2 text-left text-sm font-semibold"
          :aria-expanded="issuesOpen"
          @click="issuesOpen = !issuesOpen"
        >
          <span class="flex items-center gap-1.5">
            <ShieldAlert class="size-4" aria-hidden="true" />
            资料问题（{{ issues.length }}）
          </span>
          <ChevronDown v-if="issuesOpen" class="size-4" aria-hidden="true" />
          <ChevronRight v-else class="size-4" aria-hidden="true" />
        </button>
        <ul v-if="issuesOpen" class="mt-2 space-y-1 text-xs">
          <li v-for="(entry, index) in issues.slice(0, MAX_RENDERED)" :key="index" class="break-all">
            <span class="font-mono">{{ entry.reason }}</span>
            <span class="text-muted-foreground"> · {{ entry.evidence.record_id }}</span>
          </li>
        </ul>
      </section>

      <section v-if="conversions.length > 0" class="rounded-md border p-3">
        <button
          type="button"
          class="flex w-full items-center justify-between gap-2 text-left text-sm font-semibold"
          :aria-expanded="conversionsOpen"
          @click="conversionsOpen = !conversionsOpen"
        >
          <span class="flex items-center gap-1.5">
            <Activity class="size-4" aria-hidden="true" />
            汇率换算（{{ conversions.length }}）
          </span>
          <ChevronDown v-if="conversionsOpen" class="size-4" aria-hidden="true" />
          <ChevronRight v-else class="size-4" aria-hidden="true" />
        </button>
        <ul v-if="conversionsOpen" class="mt-2 space-y-1 text-xs">
          <li v-for="(entry, index) in conversions.slice(0, MAX_RENDERED)" :key="index" class="break-all">
            {{ entry.original.amount }} {{ entry.original.currency ?? '' }} → {{ entry.converted }}（{{ entry.rate.from }}→{{ entry.rate.to }} @ {{ entry.rate.rate }}，{{ entry.rate.source }}，{{ entry.rate.date }}）
          </li>
        </ul>
      </section>
    </div>

    <section v-if="advice.length > 0" class="rounded-md border p-3">
      <h5 class="flex items-center gap-1.5 text-sm font-semibold">
        <BadgeCheck class="size-4" aria-hidden="true" />
        引擎建议（只读）
      </h5>
      <ul class="mt-2 space-y-1 text-xs">
        <li v-for="(entry, index) in advice" :key="index" class="break-all">
          {{ adviceKindCopy(entry.kind) }} · {{ entry.evidence.length }} 条证据 ·
          {{ entry.windows.length }} 个窗口
        </li>
      </ul>
    </section>

    <section v-if="detail.traffic" class="rounded-md border p-3" data-testid="finance-traffic">
      <h5 class="flex items-center gap-1.5 text-sm font-semibold">
        <Activity class="size-4" aria-hidden="true" />
        聚合观察（仅提示，不计费用 / 账单）
      </h5>
      <p class="mt-1 text-xs text-muted-foreground">
        #18 观察投影恒为 complete=false、stable_sample=false、suitability={{ detail.traffic.suitability }}；
        它不能证明实付、完整覆盖或线上健康。0 观察不等于健康结论。
        来源、实例、代数与窗口必须与当前详情同一 Basis，不符的观察整体不显示。
      </p>
      <dl class="mt-2 grid gap-1 text-xs sm:grid-cols-2">
        <div>
          <dt class="text-muted-foreground">上游调用 / 状态样本 / 429</dt>
          <dd class="tabular-nums">
            {{ detail.traffic.observation.upstream_calls }} /
            {{ detail.traffic.observation.upstream_status_samples }} /
            {{ detail.traffic.observation.upstream_429 }}
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">失败尝试 / 渠道尝试</dt>
          <dd class="tabular-nums">
            {{ detail.traffic.observation.failed_attempts }} / {{ detail.traffic.observation.channel_attempts }}
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">观察时间 / 窗口</dt>
          <dd>{{ formatRecordedAt(detail.traffic.observation.received_at) }} · {{ formatWindow(detail.traffic.observation.window) }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">冲突 / 过期 / 试测结论</dt>
          <dd>
            {{ detail.traffic.observation.conflicting ? '冲突' : '未冲突' }} ·
            {{ detail.traffic.observation.stale ? '过期' : '未过期' }} ·
            无试测结论
          </dd>
        </div>
        <div class="sm:col-span-2">
          <dt class="text-muted-foreground">来源 / 记录标识 / 实例与代数</dt>
          <dd class="font-mono break-all">
            {{ detail.traffic.observation.evidence.source }} ·
            {{ detail.traffic.observation.evidence.record_id }} ·
            {{ detail.traffic.observation.evidence.instance_id }} ·
            g{{ detail.traffic.observation.evidence.binding_generation }}
          </dd>
        </div>
      </dl>
      <p
        v-if="detail.traffic.observation.stale || detail.traffic.observation.conflicting"
        class="mt-2 text-xs font-medium text-warning"
        data-testid="finance-traffic-attention"
      >
        该观察已过期或存在冲突：只作为待人工核对的观察历史显示，不构成当前线上健康结论。
      </p>
    </section>

    <section v-if="suggestions.length > 0" class="rounded-md border p-3" data-testid="finance-suggestions">
      <h5 class="flex items-center gap-1.5 text-sm font-semibold">
        <ShieldQuestion class="size-4" aria-hidden="true" />
        只读建议（需人工复核）
      </h5>
      <ul class="mt-2 space-y-1 text-xs">
        <li
          v-for="(entry, index) in suggestions"
          :key="index"
          class="rounded border border-dashed p-1.5"
        >
          <span class="font-medium">{{ suggestionKindCopy(entry.kind) }}</span>
          <Badge v-if="entry.requires_human_review" variant="warning" class="ml-1">
            需人工复核
          </Badge>
          <span class="block break-all text-muted-foreground">
            {{ entry.reason }} · {{ entry.evidence.length }} 条证据 ·
            窗口 {{ formatWindow(entry.window) }}
          </span>
        </li>
      </ul>
      <p class="mt-2 text-xs text-muted-foreground">
        建议不会修改调度、暂停渠道或清理数据；实际动作仍需统一的人工审批边界。
      </p>
    </section>

    <p class="text-xs text-muted-foreground">
      只读：没有写入、轮询或路由控制。金额与比例原样显示服务端十进制字符串；未知保持未知，已知的 0 显示为 0。
      不同目标各自独立，不做跨目标或跨币种求和、毛利或倍率拼接。
    </p>
  </section>
</template>
