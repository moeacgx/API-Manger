<script setup lang="ts">
import { computed, onActivated, onBeforeUnmount, onDeactivated, onMounted, ref, shallowRef, watch } from 'vue'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import SiteIcon from './SiteIcon.vue'
import { matchGroupTaxonomy } from '@/api/taxonomy'
import { formatTimestamp } from '@/lib/catalog-format'
import { RefreshCw } from '@lucide/vue'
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

const props = defineProps<{
  policyVersion: number | null
  categories: string[]
  tags: TagItem[]
  reloadToken: number
  canManageVendors: boolean
}>()
const emit = defineEmits<{
  'open-group': [target: { siteId: string; groupId: string }]
  'collect-site': [siteId: string]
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
const categoryKey = ref('')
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
const tagKey = ref('')
const modelKey = ref('')
const sort = ref<'group' | 'price'>('group')
const page = ref(1)
const pageSize = 25
const result = shallowRef<GroupCatalogResult | null>(null)
const rows = computed(() => result.value?.items ?? [])
const counts = computed(() => result.value?.counts)
const loading = ref(false)
const error = ref<CatalogApiError | null>(null)
const reference = ref<GroupCatalogRow | null>(null)
const vendorItems = ref<VendorItem[]>([])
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
    category_key: categoryKey.value || undefined,
    classification_state: classification.value || undefined,
    tag_key: tagKey.value || undefined,
    model_key: modelKey.value.trim() || undefined,
    sort: sort.value,
    page: page.value,
    limit: pageSize,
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
  try {
    const query = requestQuery()
    const read = async () => {
      const data = await fetchGroupCatalog(query, { signal: request.signal })
      if (!data || !Array.isArray(data.items) || !Number.isSafeInteger(data.total) || data.total < 0
        || data.page !== query.page || data.limit !== pageSize || data.sort !== query.sort
        || !data.counts || data.counts[scope.value] !== data.total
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
  page.value = 1
  void load()
}

function formatMultiplier(value: string | null): string {
  return value === null ? '未知' : `${value}×`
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

function collectSite(row: GroupCatalogRow) {
  if (row.site_id) emit('collect-site', row.site_id)
}

function manageAccounts(row: GroupCatalogRow) {
  if (row.site_id && row.site_name && row.collection_state === 'collected') {
    emit('manage-accounts', { siteId: row.site_id, siteName: row.site_name })
  }
}

function openRow(row: GroupCatalogRow, event?: MouseEvent | KeyboardEvent) {
  if (event?.target instanceof Element && event.target.closest('a,button,summary,details,input,select')) return
  if (row.site_id && row.group_id) {
    emit('open-group', { siteId: row.site_id, groupId: row.group_id })
  } else if (row.record_kind === 'public_reference') {
    reference.value = row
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

watch([scope, sort, () => props.reloadToken], ([nextScope, nextSort], [oldScope, oldSort]) => {
  if (nextScope !== oldScope || nextSort !== oldSort) page.value = 1
  void load()
})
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
  <section class="space-y-4" aria-labelledby="group-ranking-title">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h2 id="group-ranking-title" class="text-lg font-semibold">站点分组排行</h2>
        <p class="mt-1 max-w-3xl text-sm text-muted-foreground">
          按真实站点、来源渠道和原组身份列出分组；不因模型关联缺失而省略分组。公开快照只读，核验报价与原始倍率分开。
        </p>
      </div>
      <div class="flex gap-2">
        <Button v-if="canManageVendors" variant="outline" @click="createVendorOpen = true">维护厂商名录</Button>
        <Button variant="outline" :disabled="loading" @click="load">{{ loading ? '读取中…' : '重新读取' }}</Button>
      </div>
    </div>

    <div class="flex flex-wrap gap-2" role="group" aria-label="按站点收录状态筛选分组">
      <Button
        v-for="item in scopes"
        :key="item.key"
        :variant="scope === item.key ? 'default' : 'outline'"
        :aria-pressed="scope === item.key"
        @click="scope = item.key"
      >{{ item.label }} · {{ counts?.[item.key] ?? '—' }}</Button>
      <span v-if="counts?.unknown" class="self-center text-xs text-muted-foreground">
        未映射站点 {{ counts.unknown }} 组（仅显示在全部范围）
      </span>
    </div>

    <form class="grid gap-3 rounded-lg border p-3 md:grid-cols-4" @submit.prevent="applyFilters">
      <label class="space-y-1 text-sm">
        <span>站点、渠道、原组、别名或模型</span>
        <Input v-model="q" type="search" autocomplete="off" />
      </label>
      <label class="space-y-1 text-sm">
        <span>厂商（无元数据则未知）</span>
        <select v-model="vendor" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="">全部厂商</option>
          <option value="unknown">厂商未知</option>
          <option v-for="item in vendorItems" :key="item.key" :value="item.key">{{ item.name }} · {{ item.key }}</option>
        </select>
      </label>
      <label class="space-y-1 text-sm">
        <span>平台</span>
        <Input v-model="platform" placeholder="输入已记录的平台或 unknown" />
      </label>
      <label class="space-y-1 text-sm">
        <span>本地用途</span>
        <select v-model="categoryKey" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="">全部用途</option>
          <option v-for="category in categories" :key="category" :value="category">{{ category }}</option>
        </select>
      </label>
      <label class="space-y-1 text-sm">
        <span>细标签</span>
        <select v-model="tagKey" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="">全部标签</option>
          <option v-for="tag in tags" :key="tag.key" :value="tag.key">{{ tag.name }} · {{ tag.key }}</option>
        </select>
      </label>
      <label class="space-y-1 text-sm">
        <span>同模型价格 / 成员筛选</span>
        <Input v-model="modelKey" placeholder="model_key；公开参考可输入模型名" />
      </label>
      <label class="space-y-1 text-sm">
        <span>排序</span>
        <select v-model="sort" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
          <option value="group">按站点和分组</option>
          <option value="price">同厂商、用途、模型的已核验报价</option>
        </select>
      </label>
      <label class="space-y-1 text-sm">分类状态
        <select v-model="classification" class="h-10 w-full rounded-md border bg-background px-3 focus-visible:outline-ring">
          <option value="">全部状态</option><option value="confirmed">已确认</option>
          <option value="needs_review">待核对</option><option value="uncategorized">未分类</option>
        </select>
      </label>
      <div class="flex items-end"><Button type="submit" :disabled="loading">应用筛选</Button></div>
    </form>
    <p v-if="matchError" role="alert" class="text-sm text-danger">{{ matchError }}</p>
    <p v-else-if="matchNotice" role="status" class="text-sm">{{ matchNotice }}</p>
    <p v-if="canManageVendors && !policyVersion" role="status" class="text-sm">尚未取得规则版本，请打开分类与标签配置重新读取。</p>

    <Alert>
      <AlertDescription>
        筛选只改变本页浏览，不改变规则匹配和执行范围。来源渠道 ID 是已导入的历史归属，不表示存在独立的当前凭据；未归属记录的账号、厂商或平台显示未知。真实下游稳定性证据未接入时不以试测或公开数据代替。
      </AlertDescription>
    </Alert>

    <p v-if="sort === 'price' && rows.some((row) => row.rank_state === 'vendor_unknown')" class="rounded-md border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950" role="status">
      当前分组数据没有明确厂商字段，不能把未知厂商合并参与低价排名；已核验报价仍按模型单独展示，公开参考价保持分列。
    </p>
    <div v-if="error" class="flex flex-wrap items-center gap-3 rounded-md border border-destructive/40 p-3 text-sm text-destructive" role="alert">
      <span>{{ error.status === 401 ? '登录已失效，请重新登录。' : error.status === 403 ? '当前账号无权读取分组排行。' : error.kind === 'timeout' ? '分组排行读取超时，请重试。' : '分组排行读取失败，暂时无法显示分组和计数。' }}</span>
      <Button type="button" size="sm" variant="outline" @click="load">重试</Button>
    </div>
    <p v-else-if="!result" role="status" class="rounded-md border p-6 text-center text-sm text-muted-foreground">
      正在读取分组和范围计数…
    </p>
    <p v-else-if="result.total === 0" class="rounded-md border p-6 text-center text-sm text-muted-foreground">
      当前筛选没有分组。只有端点的来源不会生成分组。
    </p>

    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full min-w-[1180px] text-left text-sm">
        <thead class="bg-muted/40 text-muted-foreground">
          <tr>
            <th scope="col" class="p-3">站点</th>
            <th scope="col" class="p-3">账号 / 来源渠道</th>
            <th scope="col" class="p-3">原始分组</th>
            <th scope="col" class="p-3">用途 / 标签</th>
            <th scope="col" class="p-3">模型成员 / 别名</th>
            <th scope="col" class="p-3">原组倍率</th>
            <th scope="col" class="p-3">按模型折算报价</th>
            <th scope="col" class="p-3">稳定性</th>
            <th scope="col" class="p-3">来源 / 详情</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="row in rows"
            :key="row.row_id"
            tabindex="0"
            :aria-label="`${row.site_name ?? '未映射站点'}，${row.group_name}，打开详情`"
            class="cursor-pointer border-t align-top focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring"
            @click="openRow(row, $event)"
            @keydown.enter.self.stop.prevent="openRow(row, $event)"
            @keydown.space.self.stop.prevent="openRow(row, $event)"
          >
            <td class="p-3">
              <div class="flex items-center gap-2">
                <SiteIcon v-if="row.site_id" :site-id="row.site_id" :name="row.site_name ?? '未知站点'" size-class="size-8" />
                <span v-else class="grid size-8 shrink-0 place-items-center rounded-md border bg-muted text-xs" aria-hidden="true">?</span>
                <span class="font-medium">{{ row.site_name ?? '未映射站点' }}</span>
              </div>
              <span class="mt-1 block text-xs text-muted-foreground">{{ row.collection_state === 'unknown' ? '收录状态未知' : row.collection_state === 'collected' ? '已收录' : '未收录' }}</span>
              <span class="block text-xs text-muted-foreground">当前接入 {{ row.authorization_state ?? '未知' }}</span>
              <Button v-if="row.collection_state === 'uncollected' && row.site_id" size="sm" variant="outline" class="mt-2" @click="collectSite(row)">收录站点</Button>
              <Button v-if="row.collection_state === 'collected' && row.site_id" size="sm" variant="outline" class="mt-2" @click="manageAccounts(row)">账号 / 接入</Button>
            </td>
            <td class="p-3">
              <template v-if="row.account_id">
                <span class="font-medium">{{ row.account_name ?? '历史来源渠道' }}</span>
                <span class="mt-1 block text-xs text-muted-foreground">{{ row.account_source }} · 渠道 #{{ row.channel_id }}</span>
                <span v-if="row.account_parent_id" class="block text-xs text-muted-foreground">父渠道 #{{ row.account_parent_id }}</span>
                <span class="block text-xs text-muted-foreground">来源余额比例 {{ row.account_balance_scale ?? '未知' }}（不代替核验报价）</span>
                <span class="block text-xs text-muted-foreground">归档状态：渠道 {{ row.source_channel_enabled === null ? '未知' : row.source_channel_enabled ? '启用' : '停用' }} · 分组 {{ row.source_group_available === null ? '未知' : row.source_group_available ? '可用' : '不可用' }}</span>
                <span class="block text-xs text-amber-800">独立账号凭据未配置；不会回落到站点级连接</span>
              </template>
              <span v-else class="text-muted-foreground">无账号归属</span>
              <span class="mt-1 block text-xs">平台：{{ row.platform ?? '未知' }}</span>
              <span class="block text-xs">厂商：{{ row.vendor ?? '未知' }}</span>
            </td>
            <td class="p-3">
              <span class="font-medium">{{ row.group_name }}</span>
              <span class="mt-1 block text-xs text-muted-foreground">稳定键 {{ row.upstream_key }}</span>
              <span v-if="row.group_id" class="block text-xs text-muted-foreground">组 ID {{ row.group_id }}</span>
              <span class="block text-xs text-muted-foreground">{{ row.listed_line_count }} 已上架 / {{ row.line_count }} 个持久模型关联</span>
            </td>
            <td class="p-3">
              <span>{{ row.category_key ?? '无本地用途' }}</span>
              <p class="text-xs text-muted-foreground">{{ row.classification_state === 'confirmed' ? '已确认' : row.classification_state === 'uncategorized' ? '未分类' : row.classification_state === 'not_applicable' ? '公开参考' : '待核对' }}</p>
              <p v-if="row.classification_at" class="text-xs">管理员 · {{ formatTimestamp(row.classification_at) }}</p>
              <p v-else-if="row.classification_source === 'legacy_catalog'" class="text-xs">既有目录记录 · 时间未知</p>
              <template v-if="canManageVendors && row.group_id && row.site_id">
                <Button size="sm" variant="outline" :disabled="!!matching || !policyVersion || loading" @click.stop="calculate(row)"><RefreshCw aria-hidden="true" />{{ matching === row.row_id ? '计算中…' : '计算建议' }}</Button>
                <Button size="sm" variant="ghost" @click.stop="openGroup(row)">核对分类</Button>
                <details v-if="row.classification_matches.length" class="max-w-xs break-words text-xs" @click.stop>
                  <summary class="cursor-pointer py-2">关键词依据（{{ row.classification_matches.length }}）</summary>
                  <div v-for="item in row.classification_matches" :key="item.key" class="border-t py-2">
                    <strong>{{ item.key }} · {{ item.verdict === 'match' ? '匹配' : item.verdict === 'no_match' ? '不匹配' : '证据不足' }}</strong>
                    <p>{{ item.reason }} · {{ formatTimestamp(item.recorded_at) }}</p>
                    <p v-for="fact in item.evidence" :key="fact.key">{{ fact.provenance }}：{{ fact.text }}（{{ [...fact.include_terms, ...fact.exclude_terms].join('、') }}）</p>
                  </div>
                </details>
              </template>
              <span v-for="tag in row.tag_keys" :key="tag" class="mt-1 block text-xs text-muted-foreground">{{ tag }}</span>
            </td>
            <td class="p-3">
              <template v-if="row.models.length">
                <div v-for="model in row.models" :key="`${model.line_id ?? ''}:${model.key ?? model.name}`" class="mb-1 flex flex-wrap items-center gap-x-2">
                  <span>
                    {{ model.name }}<span v-if="model.key && model.key !== model.name" class="text-xs text-muted-foreground"> · {{ model.key }}</span>
                    <span class="ml-1 text-xs" :class="model.vendor_name ? 'text-primary' : 'text-muted-foreground'">厂商 {{ model.vendor_state === 'needs_review' ? '待确认' : model.vendor_name ?? '未知' }}</span>
                  </span>
                  <a v-if="model.vendor_evidence_url" :href="model.vendor_evidence_url" target="_blank" rel="noreferrer" class="text-xs text-primary underline" @click.stop>厂商证据</a>
                  <Button v-if="canManageVendors && row.group_id && model.key" size="sm" variant="ghost" @click.stop="editVendor(row, model.key, model.name)">本组归属</Button>
                  <Button v-else-if="canManageVendors && model.key" size="sm" variant="ghost" @click.stop="editVendor(row, model.key, model.name)">模型键规则</Button>
                  <Button v-else-if="canManageVendors" size="sm" variant="ghost" @click.stop="editVendor(row, null, model.name)">公开名规则</Button>
                </div>
                <span v-for="alias in row.aliases" :key="`alias:${alias}`" class="block text-xs text-muted-foreground">别名 / 来源键 {{ alias }}</span>
              </template>
              <span v-else class="text-muted-foreground">没有明确模型关联</span>
            </td>
            <td class="p-3 tabular-nums">
              {{ formatMultiplier(row.raw_multiplier) }}
              <span class="mt-1 block text-xs text-muted-foreground">原组值 / 公开参考；缺失不从模型报价推算</span>
            </td>
            <td class="p-3 tabular-nums">
              <template v-if="row.quote_state === 'verified'">
                <strong class="text-primary">{{ formatMultiplier(row.effective_multiplier) }}</strong>
                <span class="mt-1 block text-xs text-muted-foreground">模型 {{ row.quote_model_name }} · 标称倍率 {{ formatMultiplier(row.nominal_multiplier) }}</span>
                <span class="block text-xs text-muted-foreground">{{ row.currency }} / {{ row.billing_unit }} · {{ row.checked_at }}</span>
              </template>
              <span v-else class="text-muted-foreground">{{ quoteReason(row.quote_state) }}</span>
              <span v-if="sort === 'price'" class="mt-1 block text-xs text-muted-foreground">{{ rankReason(row) }}</span>
            </td>
            <td class="p-3">
              <span class="text-muted-foreground">未知</span>
              <span class="mt-1 block text-xs text-muted-foreground">缺少可归属、及时的真实下游请求样本</span>
            </td>
            <td class="p-3">
              <details v-if="row.source_references.length">
                <summary class="cursor-pointer">{{ row.source_references.length }} 条来源记录</summary>
                <ul class="mt-2 space-y-2 text-xs">
                  <li v-for="source in row.source_references" :key="`${source.source}/${source.stable_id}/${source.snapshot_id}`" class="border-l pl-2">
                    <span class="block">{{ source.source }} · {{ source.stable_id }}</span>
                    <span v-if="source.source_revision || source.channel_id" class="block">{{ source.source_revision ? '修订 ' + source.source_revision : '' }}{{ source.channel_id ? ' · 渠道 ' + source.channel_id + ' / 组 ' + source.group_id : '' }}</span>
                    <span class="block">{{ row.account_source ? '归档导出时间' : '采集时间' }} {{ source.captured_at }} · {{ source.review_required ? '待核对' : '已保存快照' }}</span>
                    <span class="block">{{ row.account_source ? '历史原始倍率' : '公开参考原值' }} {{ formatMultiplier(source.raw_multiplier) }}（不参与核验报价排名）</span>
                    <a v-if="source.url" :href="source.url" target="_blank" rel="noreferrer" class="text-primary underline">查看来源</a>
                  </li>
                </ul>
              </details>
              <Button v-if="row.site_id && row.group_id" size="sm" variant="outline" class="mt-2" @click="openGroup(row)">打开此站点 / 分组</Button>
              <Button v-else-if="row.record_kind === 'public_reference'" size="sm" variant="outline" class="mt-2" @click="reference = row">查看公开分组详情</Button>
              <span v-else class="block text-xs text-muted-foreground">来源组未映射到站点分组</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <span>本页 {{ result?.items.length ?? '—' }} 组 / 当前范围 {{ result?.total ?? '—' }} 组；筛选后计数在分页前计算。</span>
      <div class="flex gap-2">
        <Button variant="outline" size="sm" :disabled="!result || page <= 1" @click="page -= 1; load()">上一页</Button>
        <Button variant="outline" size="sm" :disabled="!result || page * pageSize >= result.total" @click="page += 1; load()">下一页</Button>
      </div>
    </div>

    <Dialog :open="reference !== null" @update:open="(open) => { if (!open) closeReference() }">
      <DialogContent class="max-h-[85dvh] overflow-y-auto">
        <DialogTitle>公开分组参考</DialogTitle>
        <DialogDescription>公开快照仅作来源参考；查看或收录都不会创建账号、授权、试测或下游绑定。</DialogDescription>
        <div v-if="reference" class="space-y-3 text-sm">
          <p class="font-medium">{{ reference.site_name }} · {{ reference.group_name }}</p>
          <p>上游稳定键：{{ reference.upstream_key }}</p>
          <p>公开原组倍率：{{ formatMultiplier(reference.raw_multiplier) }}</p>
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
