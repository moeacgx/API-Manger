<script setup lang="ts">
import { useCatalogRuleLabel } from '@/lib/catalog-rule-labels'
import { computed, onActivated, onBeforeUnmount, onDeactivated, onMounted, ref, shallowRef, watch } from 'vue'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import SiteIcon from './SiteIcon.vue'
import GroupTokenIcon from './GroupTokenIcon.vue'
import GroupTagReview from './GroupTagReview.vue'
import DirectoryChips from './DirectoryChips.vue'
import { downstreamReadings, trialReadings, type GroupReading } from '@/lib/group-observations'
import { matchGroupTaxonomy } from '@/api/taxonomy'
import { formatMultiplier, formatTimestamp } from '@/lib/catalog-format'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { ChevronRight, RefreshCw, Search, SlidersHorizontal } from '@lucide/vue'
import CatalogPagination from './CatalogPagination.vue'
import {
  createVendor,
  fetchModelVendorRule,
  fetchGroupCatalog,
  fetchVendors,
  saveModelVendorRule,
  saveGroupModelVendor,
  CatalogApiError,
  type CreateVendorInput,
  type GroupCatalogQuery,
  type GroupCatalogResult,
  type GroupCatalogRow,
  type GroupModelVendor,
  type TagItem,
  type VendorItem,
} from '@/api/catalog'

const ruleLabel = useCatalogRuleLabel()

const props = defineProps<{
  policyVersion: number | null
  initialModel?: string
  initialTag?: string
  tags: TagItem[]
  reloadToken: number
  canManageVendors: boolean
}>()
const emit = defineEmits<{
  settings: []
  'index-settings': []
  'open-group': [target: { siteId: string; groupId: string }]
  'manage-accounts': [target: { siteId: string; siteName: string }]
}>()

const scopes = [
  { key: 'all', label: '全部分组' },
  { key: 'collected', label: '已收录站点' },
  { key: 'uncollected', label: '未收录站点' },
] as const
type Scope = (typeof scopes)[number]['key']

const scope = ref<Scope>('all')
const q = ref('')
const vendor = ref('')
const platform = ref('')
const classification = ref<NonNullable<GroupCatalogQuery['classification_state']> | ''>('')
const matching = ref<string | null>(null)
const matchNotice = ref('')
const matchError = ref('')
async function calculate(row: GroupCatalogRow) {
  if (!row.group_id || !row.group_version || !props.policyVersion || matching.value) return
  matching.value = row.row_id
  matchNotice.value = matchError.value = ''
  try {
    const result = await matchGroupTaxonomy(row.group_id, {
      expected_group_version: row.group_version, expected_policy_version: props.policyVersion,
    })
    matchNotice.value = `${row.group_name}：${result.decisions.length ? '已计算本地建议' : '暂无启用的关键词规则，待核对'}`
    await load()
  } catch (cause) {
    matchError.value = (cause as CatalogApiError).kind === 'conflict'
      ? '规则或分组已变化，请重新打开分类配置并刷新分组。' : '计算未确认，请核对管理权限和证据数量后重试。'
  } finally { matching.value = null }
}
const tagKey = ref(props.initialTag ?? '')
const modelKey = ref(props.initialModel ?? '')
const sort = ref<GroupCatalogResult['sort']>('multiplier')
const filtersOpen = ref(true)
const expanded = ref<string | null>(null)
const applied = shallowRef<GroupCatalogQuery>(requestQuery())
const filterCount = computed(() => {
  const query = applied.value
  return [
    query.scope !== 'all', query.vendor, query.platform,
    query.classification_state, query.tag_key, query.model_key, query.sort !== 'multiplier',
  ].filter(Boolean).length
})
const page = ref(1)
const pageSize = 25
const result = shallowRef<GroupCatalogResult | null>(null)
const rows = computed(() => result.value?.items ?? [])
const trials = shallowRef(new Map<string, GroupReading>())
const downstream = shallowRef(new Map<string, GroupReading>())
watch([result, () => props.canManageVendors], ([data, allowed], _, cleanup) => {
  trials.value = new Map()
  downstream.value = new Map()
  if (!data || !allowed) return
  const request = new AbortController()
  const { signal } = request
  cleanup(() => request.abort())
  const model = applied.value.model_key
  // 两个来源独立更新，翻页或切换账号时丢弃上一页的请求。
  void trialReadings(data.items, model, signal).then(values => {
    if (!signal.aborted) trials.value = values
  }).catch(() => {})
  void downstreamReadings(data.items, model, signal).then(values => {
    if (!signal.aborted) downstream.value = values
  }).catch(() => {})
})
function readings(id: string) {
  return [
    { label: '7 日试测', item: trials.value.get(id) },
    { label: '下游', item: downstream.value.get(id) },
  ]
}
const counts = computed(() => result.value?.counts)
const loading = ref(false)
const error = ref<CatalogApiError | null>(null)
const reference = ref<GroupCatalogRow | null>(null)
const vendorItems = ref<VendorItem[]>([])
const directoryVendors = ref<{ key: string; name: string }[]>([])
const visibleVendors = computed(() => {
  const entries = new Map(directoryVendors.value.map(item => [item.key, item]))
  for (const item of vendorItems.value) entries.set(item.key, item)
  return [...entries.values()]
})
const platforms = ref<string[]>([])
const tagLabels = computed(() => new Map(props.tags.map(item => [item.key, item.name])))
function quickFilter(key: string, type: 'vendor' | 'tag') {
  if (type === 'vendor') vendor.value = key
  else tagKey.value = key
  applyFilters()
}
function switchSort() {
  sort.value = result.value?.sort === 'multiplier' ? 'multiplier_desc' : 'multiplier'
  applyFilters()
}
const vendorLoadError = ref(false)
const attributionTarget = ref<{ row: GroupCatalogRow; modelKey: string; modelName: string; hasModelKey: boolean; current: GroupModelVendor | null } | null>(null)
const vendorDialogOpen = ref(false)
const vendorBusy = ref(false)
const vendorError = ref<string | null>(null)
const evidenceUrl = ref('')
const attributionState = ref<'confirmed' | 'needs_review'>('confirmed')
const selectedVendorKey = ref('')
const vendorScope = ref<'group_model' | 'model_key' | 'public_name'>('group_model')
const vendorRuleVersion = ref(0)
const createVendorOpen = ref(false)
const newVendor = ref<CreateVendorInput>({ key: '', name: '', evidence_url: '' })
const createVendorError = ref<string | null>(null)
let generation = 0
let controller: AbortController | null = null
let vendorController: AbortController | null = null
let active = false

function requestQuery(): GroupCatalogQuery {
  return {
    scope: scope.value,
    q: q.value.trim() || undefined,
    vendor: vendor.value.trim() || undefined,
    platform: platform.value.trim() || undefined,
    classification_state: classification.value || undefined,
    tag_key: tagKey.value || undefined,
    model_key: modelKey.value.trim() || undefined,
    sort: sort.value,
  }
}

async function load() {
  if (!active) return
  controller?.abort()
  const request = new AbortController()
  controller = request
  const current = ++generation
  loading.value = true
  error.value = null
  result.value = null
  reference.value = null
  expanded.value = null
  try {
    const query = { ...applied.value, page: page.value, limit: pageSize }
    const read = async () => {
      const data = await fetchGroupCatalog(query, { signal: request.signal })
      if (!data || !Array.isArray(data.items) || !Number.isSafeInteger(data.total) || data.total < 0
        || data.page !== query.page || data.limit !== pageSize || data.sort !== query.sort
        || !data.counts || data.counts[query.scope ?? 'all'] !== data.total
        || ![data.counts.all, data.counts.collected, data.counts.uncollected, data.counts.unknown]
          .every(value => Number.isSafeInteger(value) && value >= 0)
        || data.counts.all !== data.counts.collected + data.counts.uncollected + data.counts.unknown
        || data.items.length !== Math.min(pageSize, Math.max(0, data.total - (data.page - 1) * pageSize))) {
        throw new CatalogApiError('invalid_response')
      }
      return data
    }
    let data = await read()
    if (current !== generation) return
    // One correction if a concurrent change removed the last page.
    if (page.value > 1 && data.items.length === 0) {
      query.page = page.value = Math.max(1, Math.ceil(data.total / pageSize))
      data = await read()
      if (current !== generation) return
      if (page.value > 1 && data.items.length === 0) throw new CatalogApiError('invalid_response')
    }
    result.value = data
    directoryVendors.value = data.vendors ?? []
    platforms.value = [...new Set([...platforms.value, ...data.items.flatMap(row => row.platform ? [row.platform] : [])])]
  } catch (cause) {
    if (current !== generation || request.signal.aborted) return
    error.value = cause instanceof CatalogApiError ? cause : new CatalogApiError('failed')
  } finally {
    if (current === generation) {
      loading.value = false
      controller = null
    }
  }
}

function applyFilters() {
  applied.value = requestQuery()
  page.value = 1
  void load()
}

function clearFilters() {
  q.value = ''
  vendor.value = ''
  platform.value = ''
  tagKey.value = ''
  modelKey.value = ''
  classification.value = ''
  scope.value = 'all'
  sort.value = 'multiplier'
  applyFilters()
}

function changePage(next: number) {
  page.value = next
  void load()
}

function rankReason(row: GroupCatalogRow): string {
  const messages: Record<GroupCatalogRow['rank_state'], string> = {
    not_requested: '未按价格排序',
    reference_only: '公开参考价不参加报价排名',
    select_model: '先选择模型',
    purpose_unknown: '本地用途未知，不能比较',
    vendor_unknown: '厂商元数据缺失，不能跨厂商比较',
    quote_unknown: '没有同口径的当前核验报价',
    ranked: row.price_rank === null ? '排名未知' : `同厂商 / 同用途 / 同模型第 ${row.price_rank} 位`,
  }
  return messages[row.rank_state]
}

function quoteReason(state: GroupCatalogRow['quote_state']): string {
  const messages: Record<GroupCatalogRow['quote_state'], string> = {
    select_model: '选择模型后读取报价',
    model_not_linked: '此组没有该模型的明确关联',
    unknown: '没有当前报价',
    unverified: '报价尚未核验',
    stale: '报价已过期',
    incomparable: '货币或计费基准不可比',
    verified: '已核验',
    public_reference: '公开参考，不是账号报价',
  }
  return messages[state]
}

function manageAccounts(row: GroupCatalogRow) {
  if (props.canManageVendors && row.site_id && row.site_name) {
    emit('manage-accounts', { siteId: row.site_id, siteName: row.site_name })
  }
}

function openGroup(row: GroupCatalogRow) {
  if (row.site_id && row.group_id) emit('open-group', { siteId: row.site_id, groupId: row.group_id })
}

function closeReference() {
  reference.value = null
}

async function loadVendors() {
  if (!active) return
  vendorController?.abort()
  const request = new AbortController()
  vendorController = request
  vendorLoadError.value = false
  try {
    const data = await fetchVendors({ signal: request.signal })
    if (!request.signal.aborted) vendorItems.value = data.items
  } catch {
    if (!request.signal.aborted) vendorLoadError.value = true
  }
}

function editVendor(row: GroupCatalogRow, modelKey: string | null, modelName: string) {
  const scope = modelKey ? 'group_model' : 'public_name'
  const identifier = modelKey ?? modelName
  attributionTarget.value = {
    row,
    modelKey: identifier,
    modelName,
    hasModelKey: modelKey !== null,
    current: modelKey ? row.group_vendor_assignments.find((assignment) => assignment.model_key === modelKey) ?? null : null,
  }
  attributionState.value = attributionTarget.value.current?.state ?? 'confirmed'
  vendorScope.value = scope
  selectedVendorKey.value = attributionTarget.value.current?.vendor_key ?? ''
  evidenceUrl.value = attributionTarget.value.current?.evidence_url ?? ''
  vendorRuleVersion.value = 0
  vendorError.value = null
  vendorDialogOpen.value = true
}

let vendorRuleReadGeneration = 0
let ruleController: AbortController | null = null
watch(vendorScope, async (scope) => {
  ruleController?.abort()
  const target = attributionTarget.value
  if (!target || !vendorDialogOpen.value) return
  const generation = ++vendorRuleReadGeneration
  if (scope === 'group_model') {
    const current = target.row.group_vendor_assignments.find((entry) => entry.model_key === target.modelKey) ?? null
    target.current = current
    vendorRuleVersion.value = current?.version ?? 0
    attributionState.value = current?.state ?? 'confirmed'
    selectedVendorKey.value = current?.vendor_key ?? ''
    evidenceUrl.value = current?.evidence_url ?? ''
    return
  }
  if (scope === 'model_key' && !target.hasModelKey) {
    vendorError.value = '没有规范模型键；不能按公开名称冒充模型键。'
    return
  }
  const identifier = scope === 'public_name' ? target.modelName : target.modelKey
  const request = new AbortController()
  ruleController = request
  try {
    const rule = await fetchModelVendorRule(scope, identifier, { signal: request.signal })
    if (generation !== vendorRuleReadGeneration || attributionTarget.value !== target) return
    vendorRuleVersion.value = rule.version
    attributionState.value = rule.state
    selectedVendorKey.value = rule.vendor_key ?? ''
    evidenceUrl.value = rule.evidence_url ?? ''
    vendorError.value = null
  } catch {
    if (generation === vendorRuleReadGeneration) vendorError.value = '读取精确模型厂商规则失败。'
  }
})

function closeVendorEditor() {
  if (vendorBusy.value) return
  vendorRuleReadGeneration++
  ruleController?.abort()
  vendorDialogOpen.value = false
  attributionTarget.value = null
  vendorError.value = null
}

async function saveVendorAttribution() {
  const target = attributionTarget.value
  if (!target) return
  const vendorKey = attributionState.value === 'confirmed' ? selectedVendorKey.value : null
  if (attributionState.value === 'confirmed' && (!vendorKey || !evidenceUrl.value.trim())) {
    vendorError.value = '确认归属需要选择厂商并提供来源证据链接。'
    return
  }
  vendorBusy.value = true
  vendorError.value = null
  try {
    const state = attributionState.value
    const evidence = evidenceUrl.value.trim() || null
    if (vendorScope.value === 'group_model') {
      if (target.row.group_id === null || target.row.group_version === null) {
        vendorError.value = '该分组没有可写入的持久目录身份。'
        return
      }
      await saveGroupModelVendor(target.row.group_id, {
        expected_group_version: target.row.group_version,
        model_key: target.modelKey,
        expected_attribution_version: target.current?.version ?? 0,
        vendor_key: vendorKey || null,
        state,
        evidence_url: evidence,
      })
    } else {
      if (vendorScope.value === 'model_key' && !target.hasModelKey) {
        vendorError.value = '该来源没有规范模型键，只能保持未知或按公开模型名另行确认。'
        return
      }
      const exact = vendorScope.value === 'public_name' ? target.modelName : target.modelKey
      await saveModelVendorRule({
        namespace: vendorScope.value,
        identifier: exact,
        expected_version: vendorRuleVersion.value,
        vendor_key: vendorKey || null,
        evidence_url: evidence,
      })
    }
    closeVendorEditor()
    await load()
  } catch {
    vendorError.value = '保存未完成；可能有并发修改。请重新读取分组和当前归属后重试。'
  } finally {
    vendorBusy.value = false
  }
}

async function submitVendor() {
  createVendorError.value = null
  try {
    await createVendor({
      key: newVendor.value.key.trim(),
      name: newVendor.value.name.trim(),
      evidence_url: newVendor.value.evidence_url.trim(),
    })
    createVendorOpen.value = false
    newVendor.value = { key: '', name: '', evidence_url: '' }
    await loadVendors()
  } catch {
    createVendorError.value = '厂商未创建；请核对唯一稳定键、名称和公开来源链接。'
  }
}

watch(() => props.reloadToken, load)
function resume() {
  if (active) return
  active = true
  void load()
  void loadVendors()
}
function suspend() {
  active = false
  generation++
  vendorRuleReadGeneration++
  controller?.abort()
  vendorController?.abort()
  platforms.value = []
  ruleController?.abort()
  loading.value = false
  result.value = null
  reference.value = null
  closeVendorEditor()
}
onMounted(resume)
onActivated(resume)
onDeactivated(suspend)
onBeforeUnmount(suspend)
</script>

<template>
  <section class="min-w-0 space-y-3" aria-label="站点分组排行">
    <form role="search" class="space-y-3" @submit.prevent="applyFilters">
      <div class="flex items-center gap-2">
        <Input v-model="q" type="search" autocomplete="off" class="min-w-0 flex-1"
          aria-label="搜索站点、分组或模型" placeholder="搜索站点、分组或模型" />
        <Button type="submit" :disabled="loading" aria-label="搜索">
          <Search aria-hidden="true" /><span class="hidden sm:inline">搜索</span>
        </Button>
        <Button type="button" variant="outline" :aria-expanded="filtersOpen" aria-controls="ranking-filters" @click="filtersOpen = !filtersOpen">
          <SlidersHorizontal aria-hidden="true" />筛选<span v-if="filterCount">（{{ filterCount }}）</span>
        </Button>
      </div>
      <div v-if="filtersOpen" id="ranking-filters" class="grid gap-3 rounded-lg border bg-card p-4 text-sm sm:grid-cols-2 lg:grid-cols-5">
        <label class="space-y-1">
          <span>收录范围</span>
          <select v-model="scope" class="h-10 w-full rounded-md border bg-background px-2">
            <option v-for="item in scopes" :key="item.key" :value="item.key">{{ item.label }}{{ counts ? `（${counts[item.key]}）` : '' }}</option>
          </select>
        </label>
        <label class="space-y-1">
          <span>排序</span>
          <select v-model="sort" class="h-10 w-full rounded-md border bg-background px-2">
            <option value="multiplier">原始倍率从低到高</option>
            <option value="multiplier_desc">原始倍率从高到低</option>
            <option value="group">按站点和分组</option>
            <option value="price">同模型核验报价</option>
          </select>
        </label>

        <label class="space-y-1">
          <span>平台</span>
          <Input v-model="platform" placeholder="平台名称" list="ranking-platforms" />
          <datalist id="ranking-platforms">
            <option v-for="item in platforms" :key="item" :value="item" />
          </datalist>
        </label>
        <label class="space-y-1">
          <span>模型</span>
          <Input v-model="modelKey" :required="sort === 'price'" :placeholder="sort === 'price' ? '选择报价排序时必填' : '精确模型名或模型键'" />
        </label>
        <label class="space-y-1">
          <span>分类状态</span>
          <select v-model="classification" class="h-10 w-full rounded-md border bg-background px-2">
            <option value="">全部状态</option>
            <option value="confirmed">已确认</option>
            <option value="needs_review">待核对</option>
            <option value="uncategorized">未分类</option>
          </select>
        </label>
        <div class="col-span-full flex flex-wrap items-center gap-2">
          <Button type="submit" size="sm" :disabled="loading">应用筛选</Button>
          <Button type="button" size="sm" variant="ghost" @click="clearFilters">清空筛选</Button>
          <Button v-if="canManageVendors" type="button" class="ml-auto" size="sm" variant="outline" @click="createVendorOpen = true">维护厂商名录</Button>
        </div>
      </div>
    </form>
    <DirectoryChips :vendors="visibleVendors" :vendor="vendor" :tags="tags" :tag="tagKey"
      @vendor="quickFilter($event, 'vendor')" @tag="quickFilter($event, 'tag')" />
    <div v-if="modelKey || canManageVendors" class="flex flex-wrap items-center gap-2">
      <Button v-if="modelKey" size="sm" variant="outline" @click="modelKey = ''; applyFilters()">{{ modelKey }} ×</Button>
      <div v-if="canManageVendors" class="ml-auto flex items-center gap-1">
        <Button variant="ghost" size="sm" @click="emit('settings')">标签规则</Button>
        <Button variant="ghost" size="sm" @click="emit('index-settings')">索引设置</Button>
      </div>
    </div>
    <p v-if="matchError" role="alert" class="text-sm text-destructive">{{ matchError }}</p>
    <p v-else-if="matchNotice" role="status" class="text-sm">{{ matchNotice }}</p>
    <div v-if="error" class="flex flex-wrap items-center gap-3 rounded-md border border-destructive/40 p-3 text-sm text-destructive" role="alert">
      <span>{{ error.kind === 'failed' ? '分组暂时无法读取。' : describeCatalogError(error).title }}<template v-if="error.status">（HTTP {{ error.status }}）</template></span>
      <Button v-if="isRetryable(error)" type="button" size="sm" variant="outline" @click="load">重试</Button>
    </div>
    <p v-else-if="!result" role="status" class="rounded-md border p-6 text-center text-sm text-muted-foreground">正在读取分组…</p>
    <div v-else-if="!result.total" role="status" class="rounded-md border p-6 text-center text-sm text-muted-foreground">
      {{ filterCount || applied.q ? '没有符合条件的分组' : '暂无分组' }}
      <Button v-if="filterCount || applied.q" variant="ghost" size="sm" @click="clearFilters">清空筛选</Button>
    </div>
    <template v-else>
      <div class="flex items-center justify-between gap-2 text-sm">
        <span class="text-muted-foreground">共 {{ result.total }} 个分组</span>
        <Button type="button" variant="ghost" size="sm" class="text-primary" @click="switchSort">
          {{ result.sort === 'price' ? '核验报价' : '分组倍率' }}{{ result.sort === 'multiplier' ? ' ↑' : result.sort === 'multiplier_desc' ? ' ↓' : '' }}
        </Button>
      </div>
      <div class="grid grid-cols-1 items-start gap-2 lg:grid-cols-2" aria-label="站点分组倍率">
        <article v-for="row in rows" :key="row.row_id" class="min-w-0 overflow-hidden rounded-lg border bg-card"
          :class="{ 'lg:col-span-2': row.collection_state === 'collected' || expanded === row.row_id }">
          <button type="button" class="grid w-full grid-cols-[minmax(0,1fr)_minmax(0,1.35fr)_auto_auto] items-center gap-2 px-3 py-3 text-left text-sm hover:bg-muted/40 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:gap-4"
            :aria-expanded="expanded === row.row_id" :aria-label="`${row.site_name ?? '未映射站点'}，${row.group_name}，查看详情`"
            @click="expanded = expanded === row.row_id ? null : row.row_id">
            <span class="flex min-w-0 items-center gap-2 font-semibold">
              <SiteIcon v-if="row.site_id" :site-id="row.site_id" :name="row.site_name ?? '未知站点'" size-class="hidden size-7 sm:grid" />
              <span class="min-w-0 [overflow-wrap:anywhere]">{{ row.site_name ?? '未映射站点' }}</span>
            </span>
            <span class="flex min-w-0 flex-wrap items-center gap-1.5 [overflow-wrap:anywhere]">
              {{ row.group_name }}
              <GroupTokenIcon v-if="row.collection_state === 'collected' && row.has_token" :previous="false" />
              <span v-for="label in row.tag_keys" :key="label" class="rounded bg-primary/10 px-1.5 py-0.5 text-xs text-primary">{{ tagLabels.get(label) ?? label }}</span>
              <span v-if="!row.tag_keys.length && row.matched_tag" class="rounded bg-muted px-1.5 py-0.5 text-xs" title="规则匹配">{{ tagLabels.get(row.matched_tag) ?? row.matched_tag }}</span>
              <span v-else-if="!row.tag_keys.length && row.tag_pending" class="text-xs text-warning">待判断</span>
              <span v-if="row.group_description?.trim()" :title="row.group_description"
                class="w-full text-xs text-muted-foreground [overflow-wrap:anywhere]"
                :class="expanded === row.row_id ? 'whitespace-pre-line' : 'line-clamp-1'">{{ row.group_description }}</span>
            </span>
            <span class="max-w-28 rounded-md bg-primary/10 px-2 py-1 font-semibold text-primary tabular-nums [overflow-wrap:anywhere]">
              <template v-if="result.sort === 'price'">{{ row.rank_state === 'ranked' ? formatMultiplier(row.effective_multiplier) ?? '—' : '—' }}</template>
              <template v-else>{{ formatMultiplier(row.raw_multiplier) ?? '—' }}</template>
            </span>
            <ChevronRight class="size-4 text-muted-foreground" :class="{ 'rotate-90': expanded === row.row_id }" aria-hidden="true" />
          </button>
          <div v-if="row.collection_state === 'collected' && (trials.has(row.row_id) || downstream.has(row.row_id))"
            class="flex flex-wrap gap-x-6 gap-y-2 border-t bg-muted/20 px-4 py-2 text-xs tabular-nums">
            <template v-for="{ label, item } in readings(row.row_id)" :key="label">
              <div v-if="item" class="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
                <span class="font-medium [overflow-wrap:anywhere]">{{ label }} · {{ item.model }}</span>
                <span v-if="item.rate">成功率 <b class="text-primary">{{ item.rate }}</b></span>
                <span v-if="item.latency">P95 延迟 <b>{{ item.latency }}</b></span>
                <span v-if="item.cache">缓存命中 <b class="text-primary">{{ item.cache }}</b></span>
                <span class="text-muted-foreground">{{ item.samples }} 次 · {{ formatTimestamp(new Date(item.recorded).toISOString()) }}</span>
              </div>
            </template>
          </div>
          <div v-if="expanded === row.row_id" class="space-y-3 border-t bg-muted/20 px-4 py-4 text-xs leading-relaxed [overflow-wrap:anywhere]">
            <div class="flex flex-wrap items-center gap-2">
              <Button v-if="row.site_id && row.group_id" size="sm" variant="outline" @click="openGroup(row)">打开分组</Button>
              <Button v-else-if="row.record_kind === 'public_reference'" size="sm" variant="outline" @click="reference = row">公开分组详情</Button>
              <Button v-if="canManageVendors && row.site_id && row.site_name" size="sm" variant="outline" @click="manageAccounts(row)">{{ row.collection_state === 'collected' ? '账号与接入' : '配置登录并收录' }}</Button>
              <Button v-if="canManageVendors && row.group_id && row.site_id" size="sm" variant="ghost" :disabled="!!matching || !policyVersion || loading" @click="calculate(row)">
                <RefreshCw aria-hidden="true" />{{ matching === row.row_id ? '计算中…' : '计算建议' }}
              </Button>
            </div>
            <GroupTagReview v-if="canManageVendors && row.group_id && !row.tag_keys.length"
              :row="row" :version="policyVersion" :tags="tags" @saved="load" @settings="emit('settings')" />
            <div class="grid gap-x-4 gap-y-1 sm:grid-cols-2">
              <p>原始倍率 {{ formatMultiplier(row.raw_multiplier) ?? '—' }} · {{ row.account_source ? '历史导入' : row.record_kind === 'public_reference' ? '公开参考' : '站点目录' }}</p>
              <p>模型报价 {{ row.quote_state === 'verified' ? formatMultiplier(row.effective_multiplier) : quoteReason(row.quote_state) }}<span v-if="result.sort === 'price'"> · {{ rankReason(row) }}</span></p>
              <p v-if="row.account_name">账号 {{ row.account_name }}<span v-if="row.platform"> · {{ row.platform }}</span></p>
              <p>范围 {{ ruleLabel(row.category_key) }}<span v-if="row.tag_keys.length"> · {{ row.tag_keys.map(key => tags.find(tag => tag.key === key)?.name ?? ruleLabel(key, '标签名称暂不可用')).join('、') }}</span></p>
              <p v-if="row.quote_state === 'verified'">{{ row.quote_model_name }} · 标称 {{ formatMultiplier(row.nominal_multiplier) }} · {{ row.currency }} / {{ row.billing_unit }} · {{ formatTimestamp(row.checked_at) }}</p>
              <p v-if="row.classification_at">分类确认于 {{ formatTimestamp(row.classification_at) }}</p>
            </div>
            <details v-if="row.models.length">
              <summary class="cursor-pointer font-medium">关联模型（{{ row.models.length }}）</summary>
              <div v-for="model in row.models" :key="`${model.line_id ?? ''}:${model.key ?? model.name}`" class="flex flex-wrap items-center gap-2 border-t py-1.5">
                <span>{{ model.name }} · {{ model.vendor_state === 'needs_review' ? '厂商待确认' : model.vendor_name ?? '厂商未知' }}</span>
                <a v-if="model.vendor_evidence_url" :href="model.vendor_evidence_url" target="_blank" rel="noreferrer" class="text-primary underline">厂商证据</a>
                <Button v-if="canManageVendors" size="sm" variant="ghost" @click="editVendor(row, model.key, model.name)">{{ model.key ? row.group_id ? '本组归属' : '模型键规则' : '公开名规则' }}</Button>
              </div>
              <p v-if="row.aliases.length">别名 {{ row.aliases.join('、') }}</p>
            </details>
            <details v-if="canManageVendors && row.classification_matches.length">
              <summary class="cursor-pointer font-medium">关键词依据（{{ row.classification_matches.length }}）</summary>
              <div v-for="item in row.classification_matches" :key="item.key" class="border-t py-2">
                <strong>{{ ruleLabel(item.key, '规则名称暂不可用') }} · {{ item.verdict === 'match' ? '匹配' : item.verdict === 'no_match' ? '不匹配' : '证据不足' }}</strong>
                <p>{{ item.reason }} · {{ formatTimestamp(item.recorded_at) }}</p>
                <p v-for="fact in item.evidence" :key="fact.key">{{ fact.provenance }} {{ fact.text }}（{{ [...fact.include_terms, ...fact.exclude_terms].join('、') }}）</p>
              </div>
            </details>
            <details v-if="row.source_references.length">
              <summary class="cursor-pointer font-medium">倍率来源（{{ row.source_references.length }}）</summary>
              <p v-for="source in row.source_references" :key="`${source.source}/${source.stable_id}/${source.snapshot_id}`" class="mt-1">
                {{ source.source }} · {{ source.stable_id }} · {{ formatMultiplier(source.raw_multiplier) ?? '—' }} · {{ formatTimestamp(source.captured_at) }}
                <span v-if="source.review_required"> · 待核对</span>
                <a v-if="source.url" :href="source.url" target="_blank" rel="noreferrer" class="ml-2 text-primary underline">查看来源</a>
              </p>
            </details>
          </div>
        </article>
      </div>
      <CatalogPagination v-if="result.total > pageSize" :page="result.page" :limit="pageSize" :total="result.total" :count="rows.length" @page="changePage" />
    </template>

    <Dialog :open="reference !== null" @update:open="(open) => { if (!open) closeReference() }">
      <DialogContent class="max-h-[85dvh] overflow-y-auto">
        <DialogTitle>公开分组参考</DialogTitle>
        <DialogDescription>公开快照仅作来源参考。保存登录信息后归入已收录，分组可用性和令牌权限需单独核对。</DialogDescription>
        <div v-if="reference" class="space-y-3 text-sm">
          <p class="font-medium">{{ reference.site_name }} · {{ reference.group_name }}</p>
          <p>上游稳定键：{{ reference.upstream_key }}</p>
          <p>公开原组倍率 {{ formatMultiplier(reference.raw_multiplier) ?? '—' }}</p>
          <p>成员：{{ reference.models.length ? reference.models.map((model) => model.name).join('、') : '未公开 / 无明确关联' }}</p>
          <ul class="space-y-2">
            <li v-for="source in reference.source_references" :key="`${source.source}/${source.stable_id}/${source.snapshot_id}`" class="border-t pt-2">
              {{ source.source }} · {{ source.stable_id }} · {{ source.captured_at }} · {{ source.review_required ? '待核对' : '来源快照' }}
              <span v-if="source.source_revision || source.channel_id" class="block text-xs">{{ source.source_revision ? '修订 ' + source.source_revision : '' }}{{ source.channel_id ? ' · 渠道 ' + source.channel_id + ' / 组 ' + source.group_id : '' }}</span>
              <a v-if="source.url" :href="source.url" target="_blank" rel="noreferrer" class="ml-2 text-primary underline">来源链接</a>
            </li>
          </ul>
          <DialogClose as-child><Button variant="outline" @click="closeReference">关闭</Button></DialogClose>
        </div>
      </DialogContent>
    </Dialog>

    <Dialog :open="vendorDialogOpen" @update:open="(open) => { if (!open) closeVendorEditor() }">
      <DialogContent class="max-h-[85dvh] overflow-y-auto">
        <DialogTitle>确认模型厂商归属</DialogTitle>
        <DialogDescription>
          归属绑定到当前站点的原组与确切模型键；来源渠道、平台、用途和相同显示名均不能代替厂商证据。保存会增加分组版本，不会改规则、试测或执行范围。
        </DialogDescription>
        <div v-if="attributionTarget" class="space-y-4">
          <p class="text-sm">{{ attributionTarget.row.site_name }} · {{ attributionTarget.row.account_name ?? '无账号归属' }} · {{ attributionTarget.row.group_name }} · {{ attributionTarget.modelKey }}</p>
          <label class="block space-y-1 text-sm">
            <span>归属适用范围</span>
            <select v-model="vendorScope" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
              <option value="group_model">仅此原组与模型</option>
              <option v-if="attributionTarget.hasModelKey" value="model_key">相同规范模型键（精确匹配）</option>
              <option value="public_name">相同公开模型名（精确匹配）</option>
            </select>
          </label>
          <label class="flex items-start gap-2 text-sm">
            <input v-model="attributionState" type="radio" value="confirmed" :disabled="vendorBusy" />
            <span>按证据确认</span>
          </label>
          <label class="flex items-start gap-2 text-sm">
            <input v-model="attributionState" type="radio" value="needs_review" :disabled="vendorBusy" />
            <span>保持待确认（不参与厂商筛选或价格排名）</span>
          </label>
          <label v-if="attributionState === 'confirmed'" class="block space-y-1 text-sm">
            <span>厂商</span>
            <select v-model="selectedVendorKey" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm" :disabled="vendorBusy">
              <option value="">选择已有厂商</option>
              <option v-for="item in vendorItems" :key="item.key" :value="item.key">{{ item.name }} · {{ item.key }}</option>
            </select>
            <span v-if="vendorLoadError" class="text-xs text-destructive">厂商名录读取失败，请重试。</span>
          </label>
          <label v-if="attributionState === 'confirmed'" class="block space-y-1 text-sm">
            <span>厂商来源证据链接</span>
            <Input v-model="evidenceUrl" type="url" autocomplete="url" :disabled="vendorBusy" />
          </label>
          <p v-if="vendorError" class="text-sm text-destructive" role="alert">{{ vendorError }}</p>
          <div class="flex justify-end gap-2">
            <Button variant="outline" :disabled="vendorBusy" @click="closeVendorEditor">取消</Button>
            <Button :disabled="vendorBusy" @click="saveVendorAttribution">{{ vendorBusy ? '保存中…' : '保存归属' }}</Button>
          </div>
        </div>
      </DialogContent>
    </Dialog>

    <Dialog :open="createVendorOpen" @update:open="(open) => { if (!open) createVendorOpen = false }">
      <DialogContent>
        <DialogTitle>新增厂商名录项</DialogTitle>
        <DialogDescription>稳定键创建后不可改；此处只登记带来源证据的厂商名，不自动标注任何分组或模型。</DialogDescription>
        <div class="space-y-3">
          <label class="block space-y-1 text-sm"><span>稳定键</span><Input v-model="newVendor.key" placeholder="如 anthropic" autocomplete="off" /></label>
          <label class="block space-y-1 text-sm"><span>显示名称</span><Input v-model="newVendor.name" /></label>
          <label class="block space-y-1 text-sm"><span>来源证据链接</span><Input v-model="newVendor.evidence_url" type="url" autocomplete="url" /></label>
          <p v-if="createVendorError" class="text-sm text-destructive" role="alert">{{ createVendorError }}</p>
          <div class="flex justify-end gap-2"><Button variant="outline" @click="createVendorOpen = false">取消</Button><Button @click="submitVendor">保存厂商</Button></div>
        </div>
      </DialogContent>
    </Dialog>
  </section>
</template>
