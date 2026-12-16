<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { EyeOff, FileText, ListFilter, LoaderCircle, TriangleAlert } from '@lucide/vue'
import {
  QualityApiError,
  isVisibleEvidence,
  type CheckKind,
  type EvidenceItem,
  type Source,
  type VisibleEvidenceItem,
} from '@/api/quality'
import type { fetchSites } from '@/api/catalog'
import type { ComparisonApi } from '@/api/quality-comparison'
import type { ComparisonDrawerItem } from '@/lib/quality-comparison'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { evidenceWindowError, type EvidenceState } from '@/composables/useQuality'
import { formatTimestamp } from '@/lib/catalog-format'
import { qualityTestFor } from '@/lib/quality-tests'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import {
  CHECK_KINDS,
  checkKindLabel,
  formatInt,
  formatPercent,
  outcomeCopy,
  sourceCopy,
} from '@/lib/quality-format'
import {
  CARD_CHECK_ORDER,
  buildModelCards,
  projectEvidenceSites,
  readCardPreferences,
  readEvidenceCatalog,
  writeCardPreferences,
  type CardPreferences,
  type PreferenceStorage,
} from '@/lib/quality-card'
import ChannelComparisonPanel from './ChannelComparisonPanel.vue'
import EvidenceDrawer from './EvidenceDrawer.vue'
import QualityCardSettingsDialog from './QualityCardSettingsDialog.vue'
import QualityChannelFilter from './QualityChannelFilter.vue'
import QualityModelCards from './QualityModelCards.vue'

// 证据：真正分页的只读端点。
// 时间窗左闭右开；分页按记录顺序由早到晚，加载更多得到的是更晚的记录。
// 当前查询只是页面数据，趋势不声称覆盖完整历史。
// 渠道质量对比（ChannelComparisonPanel）读取服务端有界汇总，按渠道、日期下钻到分组与逐轮证据；
// 它取代了原先把各渠道混在一起的每日总柱图。
// 每个测试类型一个独立页签：通过率与运行记录只取该测项自己的结果；
// 通过率分母是完成样本（通过 + 未通过），未测、证据不足、不适用与预算耗尽单列，
// 绝不跨测试类型合并，也没有「全部」合并视图。

const props = defineProps<{
  state: EvidenceState
  activeKind?: CheckKind
  lineNames: Record<string, string>
  /** 当前账号 id 的字符串；为空时不读写浏览器偏好。 */
  preferenceOwner?: string | null
  /** 管理员才显示“编辑渠道”。 */
  canEditChannel?: boolean
  /** 当前方案版本：渠道对比按精确方案版本读取。 */
  planVersion?: number | null
  /** 仅测试注入：渠道对比读取。 */
  comparisonApi?: ComparisonApi
  /** 仅测试注入：渠道对比窗口的“现在”。 */
  comparisonNow?: () => Date
  /** 仅测试注入：同源目录渠道读取。 */
  listSites?: typeof fetchSites
  /** 仅测试注入：偏好存储；不传时使用 window.localStorage。 */
  storage?: PreferenceStorage | null
}>()

const emit = defineEmits<{
  apply: [{ from: string | null; until: string | null; source: Source | null; siteId: string | null }]
  clear: []
  'load-more': []
  refresh: []
  open: [item: EvidenceItem]
  'open-channel': [{ siteId: string; intent: 'groups' | 'edit' }]
  'update:active-kind': [kind: CheckKind]
}>()

const SOURCE_OPTIONS: { value: Source | null; label: string }[] = [
  { value: null, label: '全部来源' },
  { value: 'authorized_trial', label: '正式实测' },
  { value: 'protocol_fixture', label: '协议夹具' },
  { value: 'simulation', label: '模拟' },
]

/** 页签：某个测试类型，或「其他记录」（没有可展示测项的行，不属于任何类型）。 */
type Tab = CheckKind | 'other'

const fromLocal = ref('')
const untilLocal = ref('')
const sourceDraft = ref<Source | null>(null)
const selected = ref<EvidenceItem | ComparisonDrawerItem | null>(null)
const chosenTab = ref<Tab | null>(null)
const requestedKind = computed(() => props.activeKind == null ? null : qualityTestFor(props.activeKind).kind)
const historyView = ref<'records' | 'comparison'>('records')
const modelFilter = ref('')
const groupFilter = ref('')
const modelOptions = computed(() => evidenceBlocked.value ? [] : [...new Set(props.state.items.filter(isVisibleEvidence).map(item => item.snapshot.binding.request_model))].sort())
const groupOptions = computed(() => {
  const found = new Map<string, string>()
  if (evidenceBlocked.value) return []
  for (const item of props.state.items) {
    if (!isVisibleEvidence(item)) continue
    const group = item.snapshot.binding.group_id
    found.set(group, `${item.catalog?.site_name ?? '归属未知'} / ${item.catalog?.group_name ?? group}（${group}）`)
  }
  return [...found].map(([id, label]) => ({ id, label }))
})

/** 模型卡片偏好：只保存白名单键，按账号字符串隔离。 */
const preferences = ref<CardPreferences>(readCardPreferences(props.storage, props.preferenceOwner ?? null))
const settingsOpen = ref(false)
/** 渠道下拉的草稿；点“应用筛选”后才提交。 */
const siteDraft = ref<string | null>(null)
/** 集成前的本地渠道选择：只有后端状态没有 siteId 字段时才用于本地收窄。 */
const appliedSiteLocal = ref<string | null>(null)

watch(
  () => [props.preferenceOwner, props.storage],
  () => {
    preferences.value = readCardPreferences(props.storage, props.preferenceOwner ?? null)
  },
)

function savePreferences(next: CardPreferences) {
  writeCardPreferences(props.storage, props.preferenceOwner ?? null, next)
  preferences.value = next
  settingsOpen.value = false
}

/** 后端筛选状态可能还没有 siteId（另一个工位在加）；用结构读取，不假设类型。 */
const stateSite = computed<{ known: boolean; value: string | null }>(() => {
  const filters = props.state.filters as { siteId?: unknown }
  if (Object.prototype.hasOwnProperty.call(filters, 'siteId')) {
    return { known: true, value: typeof filters.siteId === 'string' ? filters.siteId : null }
  }
  return { known: false, value: null }
})
const effectiveSiteId = computed(() =>
  stateSite.value.known ? stateSite.value.value : appliedSiteLocal.value,
)
/** 没有后端 siteId 时才在本地收窄；这类页面不能声称覆盖完整渠道。 */
const localSiteFilter = computed(() => !stateSite.value.known && effectiveSiteId.value !== null)

watch(effectiveSiteId, (value) => {
  siteDraft.value = value
}, { immediate: true })

const siteProjection = computed(() => projectEvidenceSites(evidenceBlocked.value ? [] : props.state.items))

/** 本地筛选下被排除的可展示记录：分开“别的渠道”和“无法核对”，不能当作完整渠道。 */
const unknownSiteCount = computed(() => {
  if (!localSiteFilter.value) return 0
  return props.state.items.filter(
    (item) => isVisibleEvidence(item) && readEvidenceCatalog(item) === null,
  ).length
})

const otherSiteCount = computed(() => {
  if (!localSiteFilter.value) return 0
  const site = effectiveSiteId.value
  return props.state.items.filter((item) => {
    const itemSite = isVisibleEvidence(item) ? readEvidenceCatalog(item)?.siteId : null
    return typeof itemSite === 'string' && itemSite !== site
  }).length
})

const panelItems = computed<EvidenceItem[]>(() => {
  if (evidenceBlocked.value) return []
  const site = effectiveSiteId.value
  return props.state.items.filter((item) => {
    if (!isVisibleEvidence(item)) return !modelFilter.value && !groupFilter.value
    if (localSiteFilter.value && readEvidenceCatalog(item)?.siteId !== site) return false
    if (modelFilter.value && item.snapshot.binding.request_model !== modelFilter.value) return false
    if (groupFilter.value && item.snapshot.binding.group_id !== groupFilter.value) return false
    return !requestedKind.value || item.evidence.checks.some(check => check.kind === requestedKind.value)
  })
})

const visibleItems = computed(() => panelItems.value.filter(isVisibleEvidence))
const cards = computed(() => buildModelCards(panelItems.value, preferences.value.checks))
/** 卡片列取所有卡片里出现过的已勾选测项，保证横向可比。 */
const checkColumns = computed(() =>
  CARD_CHECK_ORDER.filter((kind) =>
    cards.value.some((card) => card.checks.some((entry) => entry.kind === kind)),
  ),
)

const cardsSummary = computed(() => {
  const parts = [
    `已加载 ${formatInt(props.state.items.length)} 条证据`,
    `可展示 ${formatInt(visibleItems.value.length)} 条`,
    `${cards.value.length} 张模型卡`,
  ]
  return parts.join(' · ')
})

const KIND_ORDER: readonly CheckKind[] = CHECK_KINDS.map((item) => item.kind)

watch(
  () => props.state.key,
  () => {
    fromLocal.value = ''
    untilLocal.value = ''
    sourceDraft.value = null
    selected.value = null
    chosenTab.value = null
    siteDraft.value = null
    appliedSiteLocal.value = null
    modelFilter.value = ''
    groupFilter.value = ''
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
  return Boolean(filters.from || filters.until || filters.source || effectiveSiteId.value)
})

const appliedSiteLabel = computed(() => {
  const id = effectiveSiteId.value
  if (!id) return null
  const site = siteProjection.value.find((entry) => entry.siteId === id)
  return site ? `${site.siteName}（${site.siteId}）` : `渠道 ${id}`
})

const appliedSummary = computed(() => {
  const filters = props.state.filters
  const parts: string[] = [filters.source ? sourceCopy(filters.source).text : '全部来源']
  if (appliedSiteLabel.value) parts.push(appliedSiteLabel.value)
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

function checksOf(item: EvidenceItem) {
  return isVisibleEvidence(item) ? (item.evidence.checks ?? []) : []
}

/** Empty kinds remain discoverable. A missing record is never a passing result. */
const presentKinds = computed(() => [...KIND_ORDER])

/** 没有可展示测项的行（无可展示证据，或服务端没给测项）：单独一页，不并入任何类型。 */
const otherItems = computed(() => panelItems.value.filter((item) => checksOf(item).length === 0))

/** 应用筛选后某个测项可能整体消失：页签回落到仍然存在的第一个类型。 */
const activeTab = computed<Tab | null>(() => {
  const chosen = chosenTab.value
  if (chosen === 'other' && otherItems.value.length > 0) return 'other'
  if (requestedKind.value) return requestedKind.value
  if (chosen && chosen !== 'other' && presentKinds.value.includes(chosen)) return chosen
  return presentKinds.value[0] ?? (otherItems.value.length > 0 ? 'other' : null)
})
const activeKind = computed<CheckKind | null>(() =>
  activeTab.value && activeTab.value !== 'other' ? activeTab.value : null,
)

function selectTab(tab: Tab) {
  chosenTab.value = tab
  if (tab !== 'other') emit('update:active-kind', tab)
}

function checkOfKind(item: EvidenceItem, kind: CheckKind) {
  return checksOf(item).find((check) => check.kind === kind) ?? null
}

function itemsOfKind(kind: CheckKind): VisibleEvidenceItem[] {
  return panelItems.value.filter(
    (item): item is VisibleEvidenceItem =>
      isVisibleEvidence(item) && checkOfKind(item, kind) !== null,
  )
}

function kindCount(kind: CheckKind): number {
  return itemsOfKind(kind).length
}

const kindItems = computed(() => (activeKind.value ? itemsOfKind(activeKind.value) : []))

/** 当前页签的运行记录。 */
const rows = computed<EvidenceItem[]>(() => {
  if (activeTab.value === 'other') return otherItems.value
  if (!activeKind.value) return []
  return kindItems.value
})

interface KindSummary {
  /** 完成样本里通过的条数。 */
  passed: number
  /** 该测项自己的尝试样本数；不与其它测项相加。 */
  samples: number
  done: number
  rate: string | null
  /** 服务端判定为未配置（未测）的条数。 */
  unmeasured: number
  insufficient: number
  notApplicable: number
  budgetExhausted: number
  /** 非正式实测（夹具/模拟）的记录数；只提醒口径，不改变比率。 */
  fixture: number
  simulation: number
}

/** 该测项的统计只取它自己的结果；证据不足、不适用、未测单列，不进通过率分母。 */
function summaryOf(kind: CheckKind, list: readonly VisibleEvidenceItem[]): KindSummary {
  let passed = 0
  let failed = 0
  let samples = 0
  let unmeasured = 0
  let insufficient = 0
  let notApplicable = 0
  let budgetExhausted = 0
  let fixture = 0
  let simulation = 0
  for (const item of list) {
    const check = checkOfKind(item, kind)
    if (!check) continue
    samples += check.statistics.attempted
    if (item.source === 'protocol_fixture') fixture += 1
    else if (item.source === 'simulation') simulation += 1
    switch (check.outcome) {
      case 'passed':
        passed += 1
        break
      case 'failed':
        failed += 1
        break
      case 'insufficient_evidence':
        insufficient += 1
        break
      case 'not_configured':
        unmeasured += 1
        break
      case 'not_applicable':
        notApplicable += 1
        break
      case 'budget_exhausted':
        budgetExhausted += 1
        break
    }
  }
  const done = passed + failed
  return {
    passed,
    samples,
    done,
    rate: formatPercent(passed, done),
    unmeasured,
    insufficient,
    notApplicable,
    budgetExhausted,
    fixture,
    simulation,
  }
}

const summary = computed(() =>
  activeKind.value ? summaryOf(activeKind.value, rows.value.filter(isVisibleEvidence)) : null,
)

/** 选中测项时，行内展示的是该测项自己的结果，而不是整轮结论。 */
function rowOutcome(item: EvidenceItem) {
  const kind = activeKind.value
  const check = kind ? checkOfKind(item, kind) : null
  return check ? check.outcome : isVisibleEvidence(item) ? item.outcome : 'insufficient_evidence'
}

const kindLabel = computed(() => (activeKind.value ? checkKindLabel(activeKind.value) : '其他记录'))

function rowChecksPassed(item: EvidenceItem): string {
  const kind = activeKind.value
  const check = kind ? checkOfKind(item, kind) : null
  if (check) return `${check.statistics.successful} / ${check.statistics.attempted}`
  if (!isVisibleEvidence(item)) return '—'
  const checks = item.evidence.checks ?? []
  const passed = checks.filter((entry) => entry.outcome === 'passed').length
  return `${passed} / ${checks.length}`
}

/** 该测项这一轮自己的成功率；没有尝试样本时留空。 */
function rowMetric(item: EvidenceItem): string {
  const kind = activeKind.value
  const check = kind ? checkOfKind(item, kind) : null
  if (!check) return '—'
  return formatPercent(check.statistics.successful, check.statistics.attempted) ?? '—'
}

function rowRequests(item: EvidenceItem): string {
  const kind = activeKind.value
  if (kind) {
    const check = checkOfKind(item, kind)
    return check ? formatInt(check.statistics.attempted) : '—'
  }
  return isVisibleEvidence(item) ? formatInt(item.evidence.requests_used) : '—'
}

function apply() {
  if (windowError.value) return
  appliedSiteLocal.value = siteDraft.value
  emit('apply', {
    from: fromIso.value,
    until: untilIso.value,
    source: sourceDraft.value,
    siteId: siteDraft.value,
  })
}

function clearFilters() {
  fromLocal.value = ''
  untilLocal.value = ''
  sourceDraft.value = null
  siteDraft.value = null
  appliedSiteLocal.value = null
  modelFilter.value = ''
  groupFilter.value = ''
  emit('clear')
}

function lastSevenDays() {
  const until = new Date()
  const from = new Date(until.getTime() - 7 * 86400000)
  fromLocal.value = new Date(from.getTime() - from.getTimezoneOffset() * 60000).toISOString().slice(0, 16)
  untilLocal.value = new Date(until.getTime() - until.getTimezoneOffset() * 60000).toISOString().slice(0, 16)
  apply()
}

function retry() {
  if (props.state.items.length > 0 && props.state.hasMore) emit('load-more')
  else emit('refresh')
}

/**
 * 撤权后的持续阻断：记录撤权那一刻证据读取的单调请求序号（state.requestSeq）。
 * 此前缓存的逐轮证据（列表里的「详情」与对比下钻）在这之后一律不能再打开。
 * 判据是请求代次，不是数组引用：撤权前就已发出的读取（含分页 load-more）
 * 即使在撤权后才返回 200，其序号也不大于撤权序号，不会解锁。
 */
const revokedAtSeq = ref<number | null>(null)
const evidenceBlocked = computed(() => revokedAtSeq.value !== null)
const drawerItem = computed(() => (evidenceBlocked.value ? null : selected.value))

/** 逐轮证据由对比读取派生：对比读取被撤权（401/403）时，立即清空选中项并关闭常驻抽屉，且持续阻断重开。 */
function revokeDerivedEvidence() {
  selected.value = null
  modelFilter.value = ''
  groupFilter.value = ''
  revokedAtSeq.value = props.state.requestSeq
}

watch(() => [props.activeKind, modelFilter.value, groupFilter.value], () => {
  selected.value = null
  if (props.activeKind) chosenTab.value = null
})

watch(() => props.state.error, error => {
  if (error instanceof QualityApiError && (error.kind === 'unauthorized' || error.kind === 'forbidden')) revokeDerivedEvidence()
}, { flush: 'sync' })

/** 所有详情入口（运行记录表、窄容器卡片、对比下钻）都经过这里。 */
function openEvidence(item: EvidenceItem | ComparisonDrawerItem) {
  if (evidenceBlocked.value) return
  selected.value = item
}

// 只有撤权之后才发起、并成功完成的完整历史读取（reset，非旧分页请求）才解除；
// 读取中、失败、旧列表重渲染、撤权前发出的请求或撤权后的分页追加都不算。
watch(
  () =>
    [props.state.phase, props.state.error, props.state.appliedSeq, props.state.appliedFull] as const,
  ([phase, error, appliedSeq, appliedFull]) => {
    const from = revokedAtSeq.value
    if (from === null) return
    if (phase === 'ready' && !error && appliedFull && appliedSeq > from) revokedAtSeq.value = null
  },
)

function errorCopy() {
  return describeQualityError(props.state.error)
}
</script>

<template>
  <section aria-labelledby="evidence-heading" class="space-y-3">
    <!-- 页名由外壳承担；默认先看模型卡片，逐轮证据与样本收进「每次运行」。 -->
    <h2 id="evidence-heading" class="sr-only">证据与运行记录</h2>
    <div class="flex flex-wrap gap-2" role="group" aria-label="历史视图">
      <Button size="sm" :variant="historyView === 'records' ? 'default' : 'outline'" :aria-pressed="historyView === 'records'" @click="historyView = 'records'">测试记录</Button>
      <Button size="sm" :variant="historyView === 'comparison' ? 'default' : 'outline'" :aria-pressed="historyView === 'comparison'" @click="historyView = 'comparison'">渠道对比</Button>
    </div>
    <p v-if="historyView === 'comparison'" class="text-xs text-muted-foreground">模型与分组筛选限定已加载记录及比较口径的发现。渠道对比仍使用服务端完整口径汇总，精确分组与日期在渠道下钻中查看，不把本地筛选当作服务端统计分母。</p>
    <Alert v-if="historyView === 'comparison' && evidenceBlocked" variant="destructive" data-testid="comparison-revoked">
      <AlertTitle>读取授权已撤销或不足</AlertTitle>
      <AlertDescription>此前读取的证据已隐藏。请重新确认授权并刷新历史记录。</AlertDescription>
    </Alert>
    <p v-else-if="state.phase === 'ready' && state.items.length > 0 && panelItems.length === 0" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground">
      当前测项、模型或分组下没有可展示记录。无有效样本时通过率显示为“—”。
    </p>

    <!-- 紧凑筛选条：时间窗、来源与渠道只缩小当前查询，不改变统计口径。 -->
    <div class="flex flex-wrap items-end gap-x-3 gap-y-2 rounded-lg border border-primary/25 bg-card px-3 py-2">
      <QualityChannelFilter
        v-model="siteDraft"
        :projection="siteProjection"
        :list-sites="listSites"
      />
      <label class="grid min-w-0 gap-0.5 text-[10px] text-muted-foreground">模型（已加载记录）
        <select v-model="modelFilter" class="h-8 max-w-full rounded-md border bg-card px-2 text-xs"><option value="">全部模型</option><option v-for="model in modelOptions" :key="model">{{ model }}</option></select>
      </label>
      <label class="grid min-w-0 gap-0.5 text-[10px] text-muted-foreground">分组（精确 ID）
        <select v-model="groupFilter" class="h-8 max-w-full rounded-md border bg-card px-2 text-xs"><option value="">全部分组</option><option v-for="group in groupOptions" :key="group.id" :value="group.id">{{ group.label }}</option></select>
      </label>
      <div class="grid gap-0.5">
        <Label for="quality-evidence-from" class="text-[10px] font-normal text-muted-foreground">开始时间</Label>
        <Input id="quality-evidence-from" v-model="fromLocal" type="datetime-local" class="h-8 min-h-8 w-[11.5rem] px-2 py-0 text-[13px]" />
      </div>
      <div class="grid gap-0.5">
        <Label for="quality-evidence-until" class="text-[10px] font-normal text-muted-foreground">结束时间</Label>
        <Input id="quality-evidence-until" v-model="untilLocal" type="datetime-local" class="h-8 min-h-8 w-[11.5rem] px-2 py-0 text-[13px]" />
      </div>
      <div class="grid gap-0.5">
        <span class="flex items-center gap-1 text-[10px] text-muted-foreground">
          来源
          <HelpTip label="时间窗与分页">
            时间窗左闭右开；最长 366 天，留空表示不限。证据按记录顺序由早到晚分页，加载更多得到的是更晚的记录。
          </HelpTip>
        </span>
        <div role="group" aria-label="按来源筛选" class="flex flex-wrap gap-1">
          <button
            v-for="option in SOURCE_OPTIONS"
            :key="option.label"
            type="button"
            class="h-8 rounded-md border px-2.5 text-xs font-medium transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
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
      <div class="ml-auto flex flex-wrap items-center gap-1.5">
        <Button size="sm" variant="ghost" @click="lastSevenDays">近 7 天</Button>
        <p v-if="windowError" class="text-xs text-danger">{{ windowError }}</p>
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

    <template v-else-if="state.items.length === 0">
      <div class="rounded-lg border border-dashed bg-card p-6 text-center">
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

      <!-- 已加载为空：渠道对比入口仍在，明确说明没有可比历史、范围只来自已加载证据，不假装没有数据或覆盖全历史；
         清除筛选沿用上面的现有按钮，这里只补充“加载更多”。 -->
      <ChannelComparisonPanel
        v-if="historyView === 'comparison' && !evidenceBlocked"
        :plan-key="state.key"
        :plan-version="planVersion ?? null"
        :items="state.items"
        :can-edit-channel="canEditChannel"
        :has-more="state.hasMore"
        :loading-more="state.loadingMore"
        :can-clear-filters="false"
        :api="comparisonApi"
        :now="comparisonNow"
        @revoke="revokeDerivedEvidence"
        @load-more="emit('load-more')"
        @clear-filters="clearFilters"
      />
    </template>

    <template v-else>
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

      <!-- 渠道质量对比：服务端有界汇总，排行 → 日期 → 精确分组与逐轮证据；取代原先混合各渠道的每日总柱图。 -->
      <ChannelComparisonPanel
        v-if="historyView === 'comparison' && !evidenceBlocked"
        :plan-key="state.key"
        :plan-version="planVersion ?? null"
        :items="panelItems"
        :can-edit-channel="canEditChannel"
        :has-more="state.hasMore"
        :loading-more="state.loadingMore"
        :can-clear-filters="filtersActive"
        :api="comparisonApi"
        :now="comparisonNow"
        @open-channel="emit('open-channel', $event)"
        @open-evidence="openEvidence($event)"
        @revoke="revokeDerivedEvidence"
        @load-more="emit('load-more')"
        @clear-filters="clearFilters"
      />

      <!-- 默认视图：按渠道/分组/模型/来源拆开的模型卡片。 -->
      <section v-if="historyView === 'records'" aria-labelledby="model-cards-heading" class="space-y-2" data-testid="model-cards">
        <div class="flex flex-wrap items-start justify-between gap-2">
          <div class="flex items-center gap-1.5">
            <h3 id="model-cards-heading" class="text-sm font-semibold">模型卡片</h3>
            <HelpTip label="模型卡片口径">
              一张卡只代表精确的线路、分组、请求模型、来源与映射版本；同一模型在不同渠道/分组分别显示。
              只汇总已加载的可见证据；没有测项证据显示“—”，0 与缺失分开。Veridrop 只读 0–100 样本分数，
              模型验真不拿指纹排名当准确率。
            </HelpTip>
          </div>
          <div class="flex flex-wrap items-center gap-1.5">
            <span class="text-[11px] text-muted-foreground tabular-nums" data-testid="model-cards-summary">
              {{ cardsSummary }}
            </span>
            <Button
              variant="ghost"
              size="sm"
              class="min-h-8 px-2 text-xs"
              data-testid="card-settings-open"
              @click="settingsOpen = true"
            >
              <ListFilter aria-hidden="true" />
              列表设置
            </Button>
          </div>
        </div>

        <p
          v-if="localSiteFilter"
          class="rounded-md border border-dashed bg-muted/30 px-2 py-1.5 text-[11px] text-muted-foreground"
          data-testid="local-site-filter-note"
        >
          渠道筛选仅限已加载页，不代表该渠道的完整记录。
          <template v-if="otherSiteCount + unknownSiteCount > 0">
            另有 {{ otherSiteCount }} 条属于其他渠道、{{ unknownSiteCount }} 条渠道无法核对。
          </template>
        </p>
        <p
          v-else-if="effectiveSiteId"
          class="rounded-md border border-dashed bg-muted/30 px-2 py-1.5 text-[11px] text-muted-foreground"
          data-testid="server-site-filter-note"
        >
          渠道筛选已提交，仍只覆盖已加载的分页证据。
        </p>

        <QualityModelCards
          :key="state.key ?? 'no-plan'"
          :cards="cards"
          :checks="checkColumns"
          :metrics="preferences.metrics"
          :can-edit-channel="canEditChannel"
          @open-channel="emit('open-channel', $event)"
        />
      </section>

      <p
        v-if="hiddenCount > 0"
        class="rounded-md border border-dashed bg-muted/30 px-2 py-1.5 text-[11px] text-muted-foreground"
        data-testid="hidden-evidence-note"
      >
        本页有 {{ hiddenCount }} 条记录无可展示证据（服务端未返回来源、快照与证据，例如当前账号对该历史版本不再有范围）。
        它们在「其他记录」页签里，不计入任何测试类型的统计。
      </p>

      <!-- 次级视图：原有的测项趋势、逐轮证据与样本明细按需展开。 -->
      <details
        v-if="historyView === 'records'"
        open
        class="overflow-hidden rounded-lg border border-primary/25 bg-card"
        data-testid="round-evidence"
      >
        <summary
          class="cursor-pointer px-3 py-2 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        >
          每次运行与逐轮证据（含样本明细）
        </summary>

        <div class="space-y-3 border-t px-3 py-3">
          <!-- 独立使用时在这里选择测项，页面内复用顶部选择。 -->
          <div
            v-if="activeTab !== null && (!requestedKind || otherItems.length > 0)"
            class="flex flex-wrap items-center gap-x-1 gap-y-1 border-b"
            role="tablist"
            aria-label="测试类型"
          >
            <button
              v-for="kind in requestedKind ? [requestedKind] : presentKinds"
              :key="kind"
              type="button"
              role="tab"
              :aria-selected="activeTab === kind"
              class="-mb-px rounded-t-md border-b-2 px-3 py-1.5 text-[13px] font-medium transition-colors focus-visible:outline-2 focus-visible:outline-ring"
              :class="activeTab === kind ? 'border-primary text-primary' : 'border-transparent text-muted-foreground hover:text-foreground'"
              @click="selectTab(kind)"
            >
              {{ checkKindLabel(kind) }}
              <span class="ml-1 text-[10px] text-muted-foreground tabular-nums">{{ kindCount(kind) }}</span>
            </button>
            <button
              v-if="otherItems.length > 0"
              type="button"
              role="tab"
              :aria-selected="activeTab === 'other'"
              class="-mb-px rounded-t-md border-b-2 px-3 py-1.5 text-[13px] font-medium transition-colors focus-visible:outline-2 focus-visible:outline-ring"
              :class="activeTab === 'other' ? 'border-primary text-primary' : 'border-transparent text-muted-foreground hover:text-foreground'"
              @click="selectTab('other')"
            >
              其他记录
              <span class="ml-1 text-[10px] text-muted-foreground tabular-nums">{{ otherItems.length }}</span>
            </button>
          </div>

          <!-- 所选类型：当前筛选的通过率（只含已加载记录）。渠道间的对比与每日趋势见上方「渠道质量对比」。 -->
          <div v-if="activeKind && summary" class="grid gap-3">
        <section
          aria-labelledby="kind-summary-heading"
          data-testid="kind-summary"
          class="min-w-0 rounded-lg border border-primary/25 bg-card p-3"
        >
          <div class="flex items-center gap-1.5">
            <h3 id="kind-summary-heading" class="text-sm font-semibold">当前筛选的通过率</h3>
            <HelpTip label="通过率口径">
              分母为完成样本（通过 + 未通过）；未测（服务端未配置）、证据不足与不适用单列，不进分母，也不跨测试类型合并。
            </HelpTip>
          </div>
          <p class="mt-1 text-[11px] text-muted-foreground">{{ kindLabel }} · 已加载记录</p>
          <p class="mt-0.5 flex flex-wrap items-baseline gap-x-2">
            <span class="text-3xl font-semibold tabular-nums">{{ summary.rate ?? '—' }}</span>
            <span class="text-[11px] text-muted-foreground">
              通过 {{ summary.passed }} / 完成 {{ summary.done }}
            </span>
          </p>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            样本 {{ formatInt(summary.samples) }} 次
          </p>
          <dl class="mt-2 grid grid-cols-3 gap-2 text-center">
            <div class="rounded-md border border-dashed px-1 py-1.5">
              <dt class="text-[10px] text-muted-foreground">未测</dt>
              <dd class="text-sm tabular-nums">{{ summary.unmeasured }}</dd>
            </div>
            <div class="rounded-md border border-dashed border-warning/40 bg-warning-soft/40 px-1 py-1.5">
              <dt class="text-[10px] text-warning">证据不足</dt>
              <dd class="text-sm tabular-nums">{{ summary.insufficient }}</dd>
            </div>
            <div class="rounded-md border border-dashed px-1 py-1.5">
              <dt class="text-[10px] text-muted-foreground">不适用</dt>
              <dd class="text-sm tabular-nums">{{ summary.notApplicable }}</dd>
            </div>
          </dl>
          <p v-if="summary.budgetExhausted > 0" class="mt-1.5 text-[11px] text-warning">
            预算耗尽 {{ summary.budgetExhausted }}
          </p>
          <p v-if="summary.fixture + summary.simulation > 0" class="mt-1.5 text-[11px] text-warning">
            含非正式实测：协议夹具 {{ summary.fixture }} · 模拟 {{ summary.simulation }}；可用「来源」筛选只看正式实测。
          </p>
        </section>
      </div>

      <p
        v-else-if="activeTab === 'other'"
        class="rounded-lg border border-dashed bg-card px-3 py-2 text-[11px] text-muted-foreground"
        data-state="other-note"
      >
        这些记录没有可展示的测项结果，不属于任何测试类型，也不进入渠道对比和通过率。
      </p>

      <!-- 运行记录：每次运行一行；详情按需打开。 -->
      <section
        aria-labelledby="runs-heading"
        data-testid="evidence-runs"
        class="@container overflow-hidden rounded-lg border border-primary/25 bg-card"
      >
        <div class="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-2">
          <div class="flex items-center gap-1.5">
            <h3 id="runs-heading" class="text-sm font-semibold">每次运行</h3>
            <HelpTip label="运行记录口径">
              每行一轮；{{ activeKind ? `只显示含「${kindLabel}」的轮次，结果与样本取该测项自己的` : '这里的结果与样本按整轮展示' }}，打开详情查看测项版本与脱敏原因。
            </HelpTip>
          </div>
          <span class="text-[11px] text-muted-foreground tabular-nums">
            {{ rows.length }} 条 · 已加载 {{ state.items.length }} · {{ appliedSummary }}
          </span>
        </div>

        <p
          v-if="evidenceBlocked"
          role="status"
          class="border-b bg-warning-soft/40 px-3 py-1.5 text-[11px] text-warning"
          data-testid="evidence-revoked-note"
        >
          读取授权已撤销或会话已失效，此前读取的逐轮证据详情已关闭；刷新并成功读取新的历史后才能再次打开。
        </p>

        <p
          v-if="rows.length === 0"
          class="px-3 py-6 text-center text-sm text-muted-foreground"
          data-state="kind-empty"
        >
          已加载证据里没有「{{ kindLabel }}」记录；加载更多后重试，这不等于该测项通过或零样本。
        </p>

        <div v-else class="overflow-x-auto">
          <table data-testid="evidence-table" class="hidden w-full border-collapse text-sm @4xl:table">
            <caption class="sr-only">
              逐轮证据：每行一轮；打开详情查看测项版本、样本覆盖、脱敏原因与时间。
            </caption>
            <thead>
              <tr class="border-b bg-muted/60 text-left text-[11px] text-muted-foreground">
                <th scope="col" class="px-2 py-1.5 font-medium">记录时间</th>
                <th scope="col" class="px-2 py-1.5 font-medium">轮次</th>
                <th scope="col" class="px-2 py-1.5 font-medium">来源</th>
                <th scope="col" class="px-2 py-1.5 font-medium">线路</th>
                <th scope="col" class="px-2 py-1.5 font-medium">{{ activeKind ? `${kindLabel} 结果` : '结果' }}</th>
                <th scope="col" class="px-2 py-1.5 font-medium">样本/测项</th>
                <th v-if="activeKind" scope="col" class="px-2 py-1.5 font-medium">指标</th>
                <th scope="col" class="px-2 py-1.5 font-medium">请求</th>
                <th scope="col" class="px-2 py-1.5 font-medium">操作</th>
              </tr>
            </thead>
            <tbody class="divide-y">
              <tr v-for="item in rows" :key="item.id" class="hover:bg-primary/5">
                <td class="px-2 py-1.5 text-xs whitespace-nowrap tabular-nums">
                  {{ formatTimestamp(item.recorded_at) }}
                </td>
                <td class="px-2 py-1.5 text-xs tabular-nums">第 {{ item.round }} 轮</td>
                <td class="px-2 py-1.5">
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
                <td class="px-2 py-1.5 text-xs">
                  <p>{{ lineLabel(item) }}</p>
                  <p class="font-mono break-all text-muted-foreground">{{ item.line_id }}</p>
                </td>
                <td class="px-2 py-1.5">
                  <Badge :variant="outcomeCopy(rowOutcome(item)).tone" class="px-2 py-0 text-xs">
                    <component :is="outcomeCopy(rowOutcome(item)).icon" aria-hidden="true" />
                    {{ outcomeCopy(rowOutcome(item)).text }}
                  </Badge>
                </td>
                <td class="px-2 py-1.5 text-xs tabular-nums">{{ rowChecksPassed(item) }}</td>
                <td v-if="activeKind" class="px-2 py-1.5 text-xs font-medium tabular-nums">{{ rowMetric(item) }}</td>
                <td class="px-2 py-1.5 text-xs tabular-nums">{{ rowRequests(item) }}</td>
                <td class="px-2 py-1.5">
                  <Button variant="ghost" size="sm" :disabled="evidenceBlocked" @click="openEvidence(item)">详情</Button>
                </td>
              </tr>
            </tbody>
          </table>

          <!-- 容器不够宽时：一行证据一张可读卡片；宽表只按容器宽度出现，不依赖视口。 -->
          <ul class="divide-y @4xl:hidden" data-testid="evidence-list">
            <li v-for="item in rows" :key="item.id" class="p-3">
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
              <Button variant="outline" size="sm" class="mt-2" :disabled="evidenceBlocked" @click="openEvidence(item)">
                查看证据
              </Button>
            </li>
          </ul>
        </div>
      </section>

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
        <p v-if="state.hasMore" class="text-xs text-muted-foreground">还有未加载的证据</p>
        <HelpTip label="证据分页顺序">
          证据按记录顺序由早到晚分页；这里加载的是更晚的记录。图表与统计只覆盖已加载部分。
        </HelpTip>
      </div>
        </div>
      </details>
    </template>

    <QualityCardSettingsDialog
      :open="settingsOpen"
      :preferences="preferences"
      :owner="preferenceOwner ?? null"
      @update:open="settingsOpen = $event"
      @save="savePreferences"
    />

    <EvidenceDrawer
      :item="drawerItem"
      :line-name="drawerItem ? lineNames[drawerItem.line_id] ?? null : null"
      @close="selected = null"
    />
  </section>
</template>
