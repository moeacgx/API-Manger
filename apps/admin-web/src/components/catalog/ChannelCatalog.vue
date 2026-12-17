<script setup lang="ts">
import { computed, nextTick, onActivated, onBeforeUnmount, onDeactivated, ref, watch } from 'vue'
import { Database, Globe, KeyRound, ListChecks, Plus, Settings, ShieldCheck, Star, Tags, TriangleAlert, X } from '@lucide/vue'
import type { CatalogMetadata, CreateSiteInput, CreateTagInput, LineItem, ModelLine } from '@/api/catalog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { Input } from '@/components/ui/input'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import ManualIntakeDialog from '@/components/intake/ManualIntakeDialog.vue'
import DispatchCheckDialog from '@/components/intake/DispatchCheckDialog.vue'
import { isValidSiteId } from '@/api/quality'
import type { ChannelIntent } from '@/lib/app-pages'
import { useCatalog, type CatalogTab } from '@/composables/useCatalog'
import { describeCatalogError } from '@/lib/catalog-error'
import AddSiteDialog from './AddSiteDialog.vue'
import CatalogFilters from './CatalogFilters.vue'
import CatalogPagination from './CatalogPagination.vue'
import ModelDetailView from './ModelDetailView.vue'
import ModelLinesTable from './ModelLinesTable.vue'
import GroupRankingPanel from './GroupRankingPanel.vue'
import SiteAccountManager from './SiteAccountManager.vue'
import SiteDiscovery from './SiteDiscovery.vue'
import ImportedChannelsDialog from './ImportedChannelsDialog.vue'
import SiteDetailDrawer from './SiteDetailDrawer.vue'
import SiteList from './SiteList.vue'
import SiteGrid from './SiteGrid.vue'
import TagManagerDialog from './TagManagerDialog.vue'
import FavoritesDialog from './FavoritesDialog.vue'
import MetadataEditorDialog from './MetadataEditorDialog.vue'
import ManualCreateDialog from './ManualCreateDialog.vue'
import TaxonomyManagerDialog from './TaxonomyManagerDialog.vue'
import { useFavorites } from '@/composables/useFavorites'
import { useTaxonomy } from '@/composables/useTaxonomy'
import { useSources } from '@/composables/useSources'
import { useAdminRole } from '@/composables/useAdminRole'
import type { MetadataTarget } from '@/composables/useCatalogMetadata'
import type { ManualTarget } from '@/composables/useCatalogManualCreate'
import { bumpSiteIcon } from '@/lib/site-icon-refresh'

// 角色来自 App.vue 已由服务端会话确认的身份，不额外请求、不从本地存储推断。
// 只有精确 administrator 显示分类写入口；其余角色或角色丢失时隐藏，只读摘要与收藏不受影响。
// 渠道管理只维护已收录站点，站点发现与新增统一放在渠道与分组。
// heading/description：两个页面共用这套目录能力，但页面标题不同，说明文字跟随当前视图。
// channelIntent：模型测试证据卡片发来的一次性直达意图（带自增 nonce）。
// 只按精确站点 ID 打开现有站点抽屉；“groups”滚动到分组区，“edit”经已授权的站点资料路径打开编辑，
// 角色或可写状态没有确认前不会打开编辑，也不触发任何写入。同一 nonce 只处理一次。
const props = withDefaults(
  defineProps<{
    role?: string | null
    initialTab?: CatalogTab
    management?: boolean
    siteDirectoryRequest?: number
    heading?: string
    description?: string
    channelIntent?: ChannelIntent | null
  }>(),
  {
    channelIntent: null,
    initialTab: 'models',
    heading: '目录',
    description: '倍率为折算后的服务端原值；缺项显示待核对，不参与最低价比较。收录、授权与上架各自独立。',
  },
)
// 目录页有两种首屏：模型汇总（外壳渲染“渠道与分组”H1）和模型详情（详情页自己渲染模型名 H1）。
// 只上报“是否处于详情”，由外壳决定是否让出通用页名；不传模型名，也不改变任何请求。
const emit = defineEmits<{
  'detail-change': [open: boolean]
  'browse-sites': []
  'open-quality': [payload: { target?: LineItem; modelKey?: string }]
}>()

function openQuality(target?: LineItem, modelKey?: string) {
  emit('open-quality', { target, modelKey })
}
const canManageTaxonomy = computed(() => props.role === 'administrator')
const discovering = ref(false)
watch(canManageTaxonomy, (allowed) => { if (!allowed) discovering.value = false })
const initialTab = props.management ? 'collected' : props.siteDirectoryRequest ? 'all' : props.initialTab

const {
  view,
  lines,
  sites,
  tags,
  detail,
  notice,
  mutating,
  lastSavedGroupId,
  detailRefresh,
  classificationFailure,
  canReturnToSite,
  categories: existingCategories,
  activeTags,
  hasFilters,
  cancelList,
  setTab,
  browseSites,
  submitSearch,
  setCategory,
  toggleTag,
  clearFilters,
  clearModelFilter,
  focusModel,
  setPage,
  openSite,
  closeDetail,
  showModel,
  backToSite,
  addSite,
  createTag,
  saveClassification,
  refreshDetail,
  dismissClassificationFailure,
  reload,
  retryTags,
  dismissNotice,
} = useCatalog({ initialTab })

// 个人收藏：所有者由服务端会话决定，已收藏状态以收藏列表为准。
const favorites = useFavorites()
const {
  status: favoriteStatus,
  pending: favoritePending,
  actionError: favoriteError,
  add: addFavorite,
  remove: removeFavorite,
  dismissActionError: dismissFavoriteError,
} = favorites

const favoritesOpen = ref(false)
type DirectoryView = CatalogTab | 'groups'
const directoryView = ref<DirectoryView>(initialTab)
const showHeading = computed(() => !isModelDetail.value && (directoryView.value !== 'groups' || discovering.value))
watch(() => props.siteDirectoryRequest, () => {
  if (props.management) return
  discovering.value = false
  directoryView.value = 'all'
  browseSites()
})
const groupCatalogReloadToken = ref(0)
const pendingRankedGroup = ref<{ siteId: string; groupId: string } | null>(null)
const accountSite = ref<{ id: string; name: string } | null>(null)
const accountManager = ref<InstanceType<typeof SiteAccountManager> | null>(null)
const pendingSiteEditId = ref<string | null>(null)
// Account archive projections must be read again after a role change.
watch(() => props.role, () => {
  closeDetail()
  accountSite.value = null
  pendingSiteEditId.value = null
  groupCatalogReloadToken.value++
  if (directoryView.value !== 'groups' && !discovering.value) void reload()
})
// 每次打开都重新读取，以服务端的收藏列表为准。
watch(favoritesOpen, (open) => {
  if (open) void favorites.loadFirst()
})

/** 从收藏列表打开分组：先关闭收藏对话框，再打开站点抽屉。 */
function onOpenFavoriteSite(id: string) {
  favoritesOpen.value = false
  openSite(id)
}

// 分类配置只在管理员打开对话框时读取，避免普通浏览多发请求。
const taxonomy = useTaxonomy({ autoLoad: false })
const categories = computed(() => taxonomy.overview.value.phase === 'ready'
  ? taxonomy.rules.value.filter(r => r.kind === 'category' && r.configuration.active).map(r => r.key)
  : existingCategories.value)
watch(directoryView, tab => {
  if (tab === 'groups' && canManageTaxonomy.value) void taxonomy.loadOverview()
})
// The initial overview only supplies the editor version. It must not cancel
// the ranking and tags already loading on entry.
let knownPolicyVersion: number | null = null
watch(taxonomy.policyVersion, version => {
  if (version === null) return
  if (knownPolicyVersion !== null && version !== knownPolicyVersion) {
    groupCatalogReloadToken.value++
    void retryTags()
  }
  knownPolicyVersion = version
})
const taxonomyOpen = ref(false)
watch(taxonomyOpen, (open) => {
  if (open) {
    void taxonomy.loadOverview()
    void taxonomy.loadHistory()
  }
})

// 来源能力、回执与刷新：只在打开站点抽屉时读取，是否可刷新只看服务端声明。
const sources = useSources({ autoLoad: false })
// 显式分析要带政策版本：抽屉打开时读取一次，未读到时抽屉里的分析按钮保持禁用。
watch(
  () => detail.value.phase,
  (phase) => {
    if (phase === 'ready') {
      if (sources.capabilities.value.phase === 'idle') void sources.loadCapabilities()
      if (taxonomy.overview.value.phase === 'idle') void taxonomy.loadOverview()
    }
  },
)

// 展示资料编辑入口只给管理员：角色只读 GET /auth/session，读不到时隐藏入口。
// 隐藏只是显示层，写权限仍由服务端按角色与 Origin 裁决。
// 只在打开站点详情时读一次，普通浏览目录不额外查询会话。
const adminRole = useAdminRole({ autoLoad: false })
const { canEdit: canEditMetadata } = adminRole
watch(
  () => detail.value.phase,
  (phase) => {
    if (phase === 'ready') void adminRole.load()
  },
)

/** 正在编辑展示资料的对象；为 null 时对话框关闭。 */
const metadataTarget = ref<MetadataTarget | null>(null)

function onEditMetadata(target: MetadataTarget) {
  metadataTarget.value = target
}

function editCollectedSite(siteId: string) {
  if (props.role !== 'administrator' || !isValidSiteId(siteId)) return
  pendingSiteEditId.value = siteId
  openSite(siteId)
}

/**
 * 保存成功后的刷新：站点图标立刻换一个同源地址重新请求，名称与当前详情按服务端重读。
 * 只刷新已打开的对象与当前列表，不改变已选站点、页签或筛选。
 */
function onMetadataSaved(metadata: CatalogMetadata) {
  if (metadata.kind === 'site') bumpSiteIcon(metadata.id)
  if (detail.value.phase === 'ready') void refreshDetail(detail.value.id)
  groupCatalogReloadToken.value += 1
  void reload()
}

// ---- 模型测试直达意图 ----
// pending 只在当前站点详情仍是目标站点时有效：详情换成别的站点、关闭、读取失败、页面停用、
// 意图被撤销或编辑权限被撤销，都会作废它；迟到的详情不会再打开别的渠道或编辑。
const pendingIntent = ref<ChannelIntent | null>(null)
let handledNonce = 0
let scrollTimer: ReturnType<typeof setTimeout> | null = null
let rankedGroupScrollTimer: ReturnType<typeof setTimeout> | null = null

function cancelScroll() {
  if (scrollTimer !== null) clearTimeout(scrollTimer)
  scrollTimer = null
}

function cancelRankedGroupScroll() {
  if (rankedGroupScrollTimer !== null) clearTimeout(rankedGroupScrollTimer)
  rankedGroupScrollTimer = null
}

/** 抽屉内容在弹层里渲染，可能晚一拍才出现：有限次重试，找不到就放弃，不影响抽屉本身。 */
function scrollToGroups(attempt = 0) {
  cancelScroll()
  const heading = document.getElementById('groups-title')
  if (heading) {
    const section = heading.closest('section') ?? heading
    if (typeof section.scrollIntoView === 'function') section.scrollIntoView({ block: 'start' })
    return
  }
  if (attempt >= 5) return
  scrollTimer = setTimeout(() => scrollToGroups(attempt + 1), 0)
}

watch(
  () => props.channelIntent,
  (next) => {
    if (!next) {
      pendingIntent.value = null
      cancelScroll()
      return
    }
    if (next.nonce <= handledNonce) return
    handledNonce = next.nonce
    // 站点名不是 ID：只接受合规的精确站点 ID，其余一律忽略。
    if (!isValidSiteId(next.siteId) || (next.intent !== 'groups' && next.intent !== 'edit')) return
    pendingIntent.value = { siteId: next.siteId, intent: next.intent, nonce: next.nonce }
    cancelScroll()
    openSite(next.siteId)
  },
  { immediate: true },
)

watch(
  [detail, pendingIntent, () => adminRole.phase.value, canEditMetadata, () => props.role],
  () => {
    const pending = pendingIntent.value
    if (!pending) return
    const current = detail.value
    if (current.phase === 'closed' || current.id !== pending.siteId) {
      pendingIntent.value = null
      return
    }
    if (current.phase === 'loading') return
    // 失败或回执里的站点不是目标站点（异常响应）：作废，不当作目标渠道处理。
    if (current.phase === 'error' || current.detail.site?.id !== pending.siteId) {
      pendingIntent.value = null
      return
    }
    if (pending.intent === 'groups') {
      pendingIntent.value = null
      void nextTick(() => scrollToGroups())
      return
    }
    // 编辑：等会话角色读完。读不到或不是管理员时只读，不打开编辑、不写任何东西。
    if (adminRole.phase.value === 'loading' || adminRole.phase.value === 'idle') return
    pendingIntent.value = null
    if (props.role === 'administrator' && canEditMetadata.value) {
      onEditMetadata({ kind: 'site', id: current.id, name: current.detail.site.name })
    }
  },
  { flush: 'post' },
)

onDeactivated(() => {
  pendingIntent.value = null
  pendingRankedGroup.value = null
  cancelScroll()
  cancelRankedGroupScroll()
})
onBeforeUnmount(() => {
  cancelScroll()
  cancelRankedGroupScroll()
})

/** 抽屉里“单独试测”复用页面已有的手动试测对话框。 */
function onDrawerManualIntake(line: ModelLine) {
  manualLine.value = {
    ...line,
    site_id: '',
    site_name: '',
    group_id: '',
    group_name: '',
    category_key: '',
    confirmed_tag_keys: [],
  }
}

/**
 * 手动新增的目标：分组挂在当前站点下，线路挂在所选分组下；为 null 时对话框关闭。
 * 入口只给管理员；换站点、关闭详情或失去管理员角色时清空，迟到结果由对话框内部丢弃。
 */
const manualTarget = ref<ManualTarget | null>(null)

function onAddManual(target: ManualTarget) {
  if (!canEditMetadata.value) return
  manualTarget.value = target
}

watch(
  () => (detail.value.phase === 'closed' ? null : detail.value.id),
  () => {
    manualTarget.value = null
  },
)
watch(canEditMetadata, (can) => {
  if (!can) manualTarget.value = null
})

/**
 * 只有 201 且回执白名单全部对上才会走到这里：重读当前详情与列表，
 * 不改变已选站点、页签、筛选或分页，也不自动上架。
 */
function onManualCreated() {
  if (detail.value.phase === 'ready') void refreshDetail(detail.value.id)
  groupCatalogReloadToken.value += 1
  void reload()
}

const addOpen = ref(false)
const tagOpen = ref(false)
const addError = ref<string | null>(null)
const tagError = ref<string | null>(null)

// 角色丢失（reader、未知或读不到）时立刻收起分类写对话框；迟到响应不会重开。
watch(canManageTaxonomy, (can) => {
  if (can) return
  taxonomyOpen.value = false
  tagOpen.value = false
  tagError.value = null
})
/** 手动加入试测的目标线路；为 null 时对话框关闭。 */
const manualLine = ref<LineItem | null>(null)
/**
 * 手动试测的倍率上限：取该线路当前的折算倍率。
 * 只有可比且有有效数值的报价才给上限；缺项保留 null，由对话框提示管理员补齐，不补 0。
 */
const manualMaxMultiplier = computed(() => {
  const quote = manualLine.value?.quote
  if (!quote || quote.state !== 'comparable') return null
  const value = quote.effective_multiplier?.trim()
  return value && /^\d+(?:\.\d+)?$/.test(value) ? value : null
})

function onTab(value: string | number) {
  if (typeof value !== 'string') return
  if (props.management) return
  if (value === 'groups') {
    directoryView.value = 'groups'
    cancelList()
    return
  }
  if (!['models', 'all', 'collected', 'uncollected'].includes(value)) return
  const resumeList = directoryView.value === 'groups' && view.value.tab === value
  directoryView.value = value as CatalogTab
  if (resumeList) void reload()
  else setTab(value as CatalogTab)
}

function openRankedGroup(target: { siteId: string; groupId: string }) {
  if (!isValidSiteId(target.siteId) || !target.groupId) return
  pendingRankedGroup.value = target
  openSite(target.siteId)
}

async function focusRankedGroup(siteId: string, groupId: string, attempt = 0) {
  await nextTick()
  const element = [...document.querySelectorAll<HTMLElement>('[data-catalog-group-id]')]
    .find((candidate) => candidate.dataset.catalogGroupId === groupId)
  if (detail.value.phase !== 'ready' || detail.value.id !== siteId) return
  if (!element) {
    if (attempt >= 5) {
      pendingRankedGroup.value = null
      return
    }
    rankedGroupScrollTimer = setTimeout(() => void focusRankedGroup(siteId, groupId, attempt + 1), 0)
    return
  }
  element.scrollIntoView({ block: 'start' })
  element.focus({ preventScroll: true })
  pendingRankedGroup.value = null
  cancelRankedGroupScroll()
}

watch(
  () => detail.value.phase,
  (phase) => {
    const target = pendingRankedGroup.value
    if (!target) return
    if (phase === 'error' || phase === 'closed') {
      pendingRankedGroup.value = null
      return
    }
    if (phase === 'ready' && 'id' in detail.value && detail.value.id === target.siteId) {
      void focusRankedGroup(target.siteId, target.groupId)
    }
  },
)

watch(
  [detail, canEditMetadata],
  ([current, canEdit]) => {
    const siteId = pendingSiteEditId.value
    if (!siteId) return
    if (current.phase === 'closed' || current.phase === 'error' || (current.phase !== 'loading' && current.id !== siteId)) {
      pendingSiteEditId.value = null
      return
    }
    if (current.phase !== 'ready') return
    if (!canEdit) {
      pendingSiteEditId.value = null
      return
    }
    pendingSiteEditId.value = null
    onEditMetadata({ kind: 'site', id: siteId, name: current.detail.site.name })
  },
  { flush: 'post' },
)

function accessChanged(siteId: string) {
  groupCatalogReloadToken.value++
  if (directoryView.value !== 'groups') void reload()
  if (detail.value.phase === 'ready' && detail.value.id === siteId) void refreshDetail(siteId)
}

function openAccountManager(siteId: string, name?: string | null) {
  if (!canManageTaxonomy.value || !isValidSiteId(siteId)) return
  const site = sites.value.items.find((item) => item.id === siteId)
  accountSite.value = { id: siteId, name: name ?? site?.name ?? siteId }
}

// 管理页只从站点抽屉进入模型对比，返回时恢复原站点列表。
const detailModelKey = computed(() => view.value.modelKey ?? '')
const isModelDetail = computed(() => view.value.tab === 'models' && detailModelKey.value !== '')
function compareFromSite(key: string) {
  if (!props.management) directoryView.value = 'models'
  showModel(key)
}
function returnToSite() {
  backToSite()
  directoryView.value = view.value.tab
}

// KeepAlive 下页面会被缓存：切回本页时要重新报告当前层级，
// 否则缓存中的详情页重新出现时，外壳会错误地补回通用页名。
// 离开本页由 App 在页面切换时复位，不在这里发 false，避免与另一目录实例的激活顺序互相覆盖。
watch(isModelDetail, (open) => emit('detail-change', open), { immediate: true })
let resumed = false
onActivated(() => {
  emit('detail-change', isModelDetail.value)
  if (resumed && discovering.value) groupCatalogReloadToken.value++
  if (resumed && directoryView.value !== 'groups' && sites.value.phase !== 'loading') void reload()
  resumed = true
})

async function submitAddSite(input: CreateSiteInput) {
  addError.value = null
  const result = await addSite(input)
  if (result.ok) {
    addOpen.value = false
    directoryView.value = result.value.collection_state
    return
  }
  addError.value = describeCatalogError(result.error).detail
}

async function submitTag(input: CreateTagInput) {
  if (!canManageTaxonomy.value) return
  tagError.value = null
  const result = await createTag(input)
  if (result.ok) {
    tagOpen.value = false
    return
  }
  tagError.value = describeCatalogError(result.error).detail
}

async function onSaveClassification(payload: {
  groupId: string
  categoryKey: string | null
  tagKeys: string[]
  expectedVersion: number
}) {
  const result = await saveClassification(payload.groupId, {
    category_key: payload.categoryKey,
    tag_keys: payload.tagKeys,
    expected_version: payload.expectedVersion,
  })
  if (result.ok) groupCatalogReloadToken.value += 1
}

/** 结构化导入成功：重新读取当前站点详情与目录列表，避免继续展示旧证据。 */
function onSourceImported() {
  if (detail.value.phase === 'ready') void refreshDetail(detail.value.id)
  groupCatalogReloadToken.value += 1
  void reload()
}
</script>

<template>
  <section :aria-labelledby="showHeading ? 'catalog-title' : undefined" class="space-y-5">
    <!-- 模型详情是独立层级：目录自己的标题行与“添加站点/收藏/标签”等目录操作让位给详情页首屏，
         与 Demo 一样，进入模型后页面上只剩返回入口和模型本身，不再叠一行“目录”。 -->
    <div v-if="showHeading" class="flex flex-wrap items-start justify-between gap-4">
      <div class="flex min-w-0 items-center gap-2">
        <h2 id="catalog-title" class="text-lg font-semibold">{{ heading }}</h2>
        <HelpTip label="目录口径">{{ description }}</HelpTip>
      </div>
      <div v-if="management" class="flex flex-wrap gap-2">
        <DispatchCheckDialog v-if="canManageTaxonomy" />
        <Button v-if="canManageTaxonomy" variant="outline" @click="emit('browse-sites')">
          <Plus aria-hidden="true" />去收录站点
        </Button>
      </div>
      <div v-else class="flex flex-wrap gap-2">
        <Button v-if="canManageTaxonomy" variant="outline" @click="taxonomyOpen = true">
          <Settings aria-hidden="true" />
          分类配置
        </Button>
        <Button variant="outline" @click="favoritesOpen = true">
          <Star aria-hidden="true" />
          我的收藏
        </Button>
        <Button v-if="canManageTaxonomy" variant="outline" @click="tagOpen = true">
          <Tags aria-hidden="true" />
          稳定标签
        </Button>
        <ImportedChannelsDialog v-if="canManageTaxonomy" @open-site="openSite" />
        <Button v-if="canManageTaxonomy" variant="outline" data-action="discover" :aria-expanded="discovering" @click="discovering = !discovering">
          <Globe aria-hidden="true" />{{ discovering ? '返回目录' : '站点采集' }}
        </Button>
        <Button @click="addOpen = true">
          <Plus aria-hidden="true" />
          添加站点
        </Button>
      </div>
    </div>

    <Alert v-if="notice" :variant="notice.tone === 'error' ? 'destructive' : 'default'">
      <TriangleAlert
        v-if="notice.tone === 'error'"
        class="mt-0.5 size-5 shrink-0 text-danger"
        aria-hidden="true"
      />
      <ShieldCheck v-else class="mt-0.5 size-5 shrink-0 text-success" aria-hidden="true" />
      <div class="flex min-w-0 flex-1 items-start justify-between gap-2">
        <AlertDescription>{{ notice.text }}</AlertDescription>
        <Button variant="ghost" size="sm" aria-label="关闭提示" @click="dismissNotice()">
          <X aria-hidden="true" />
        </Button>
      </div>
    </Alert>

    <Alert v-if="favoriteError" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="flex min-w-0 flex-1 items-start justify-between gap-2">
        <AlertDescription>
          收藏操作没有完成：{{ describeCatalogError(favoriteError.error).title }}。
        </AlertDescription>
        <Button variant="ghost" size="sm" aria-label="关闭收藏提示" @click="dismissFavoriteError()">
          <X aria-hidden="true" />
        </Button>
      </div>
    </Alert>

    <!-- 模型详情：从模型目录点开单独的层级；退出后回到目录与原来的页签、筛选。 -->
    <template v-if="isModelDetail">
      <ModelDetailView
        :state="lines"
        :tags="tags.items"
        :model-key="detailModelKey"
        :return-to-site="management"
        :has-filters="hasFilters"
        :busy="mutating"
        @back="management ? returnToSite() : clearModelFilter()"
        @open-site="openSite"
        @manual-intake="manualLine = $event"
        @open-quality="openQuality($event)"
        @clear-filters="management ? returnToSite() : clearFilters()"
        @retry="reload"
      />
      <CatalogPagination
        v-if="lines.phase === 'ready' && lines.items.length > 0"
        :page="lines.page"
        :limit="lines.limit"
        :total="lines.total"
        :count="lines.items.length"
        :disabled="mutating"
        @page="setPage"
      />
    </template>

    <SiteDiscovery v-else-if="discovering" :sources="sources" :busy="mutating" :reload-token="groupCatalogReloadToken" @manage-accounts="openAccountManager($event.siteId, $event.siteName)" @open="openSite" @imported="onSourceImported" @add-site="addOpen = true" />
    <Tabs v-else :model-value="directoryView" @update:model-value="onTab">
      <TabsList v-if="!management" aria-label="渠道目录视图">
        <TabsTrigger value="models">
          <ListChecks aria-hidden="true" />
          模型目录
        </TabsTrigger>
        <TabsTrigger value="groups">
          <Tags aria-hidden="true" />
          站点分组排行
        </TabsTrigger>
        <TabsTrigger value="all">全部站点</TabsTrigger>
        <TabsTrigger value="collected">
          <Database aria-hidden="true" />
          已收录站点
        </TabsTrigger>
        <TabsTrigger value="uncollected">
          <Globe aria-hidden="true" />
          未收录站点
        </TabsTrigger>
      </TabsList>

      <div class="mt-4 space-y-4">
        <CatalogFilters
          v-if="directoryView !== 'groups'"
          :tab="view.tab"
          :q="view.q"
          :category-key="view.categoryKey"
          :tag-key="view.tagKey"
          :model-key="view.modelKey"
          :categories="categories"
          :tags="activeTags"
          @search="submitSearch"
          @category="setCategory"
          @tag="toggleTag"
          @clear="clearFilters"
          @clear-model="clearModelFilter"
        />

        <TabsContent v-if="!management" value="models" class="space-y-4">
          <ModelLinesTable
            :state="lines"
            :tags="tags.items"
            :has-filters="hasFilters"
            :busy="mutating"
            :model-key="null"
            @open-site="openSite"
            @open-model="focusModel"
            @manual-intake="manualLine = $event"
            @open-quality="openQuality($event)"
            @clear-filters="clearFilters"
            @retry="reload"
          />
          <CatalogPagination
            v-if="lines.phase === 'ready' && lines.items.length > 0"
            :page="lines.page"
            :limit="lines.limit"
            :total="lines.total"
            :count="lines.items.length"
            :disabled="mutating"
            @page="setPage"
          />
        </TabsContent>

        <TabsContent v-if="!management" value="groups" class="space-y-4">
          <GroupRankingPanel
            v-if="directoryView === 'groups'"
            :policy-version="taxonomy.policyVersion.value"
            :categories="categories"
            :tags="tags.items"
            :reload-token="groupCatalogReloadToken"
            :can-manage-vendors="canManageTaxonomy"
            @open-group="openRankedGroup"
            @manage-accounts="openAccountManager($event.siteId, $event.siteName)"
          />
        </TabsContent>

        <component :is="management ? 'div' : TabsContent" v-if="management || directoryView === 'all'" :value="directoryView" class="space-y-4">
          <SiteGrid
            :state="sites"
            :tab="management ? 'collected' : 'all'"
            :role="role"
            :has-filters="view.q !== ''"
            :busy="mutating"
            @access-changed="accessChanged"
            :favorite-status="favoriteStatus"
            :favorite-pending="favoritePending"
            @favorite-add="addFavorite"
            @favorite-remove="removeFavorite"
            @open="openSite"
            @open-group="openRankedGroup"
            @saved="onMetadataSaved"
            @add-site="addOpen = true"
            @clear-filters="clearFilters"
            @retry="reload"
            @page="setPage"
          />
        </component>

        <TabsContent v-if="!management" value="collected" class="space-y-4">
          <SiteList
            :state="sites"
            tab="collected"
            :has-filters="view.q !== ''"
            :busy="mutating"
            :role="role"
            :can-edit-site="role === 'administrator'"
            :favorite-status="favoriteStatus"
            :favorite-pending="favoritePending"
            @open="openSite"
            @collect="openAccountManager($event)"
            @manage-accounts="openAccountManager($event)"
            @edit-site="editCollectedSite"
            @favorite-add="addFavorite"
            @favorite-remove="removeFavorite"
            @add-site="addOpen = true"
            @clear-filters="clearFilters"
            @retry="reload"
          />
          <CatalogPagination
            v-if="sites.phase === 'ready' && sites.items.length > 0"
            :page="sites.page"
            :limit="sites.limit"
            :total="sites.total"
            :count="sites.items.length"
            :disabled="mutating"
            @page="setPage"
          />
        </TabsContent>

        <TabsContent v-if="!management" value="uncollected" class="space-y-4">
          <SiteList
            :state="sites"
            tab="uncollected"
            :has-filters="view.q !== ''"
            :busy="mutating"
            :role="role"
            :favorite-status="favoriteStatus"
            :favorite-pending="favoritePending"
            @open="openSite"
            @collect="openAccountManager($event)"
            @favorite-add="addFavorite"
            @favorite-remove="removeFavorite"
            @add-site="addOpen = true"
            @clear-filters="clearFilters"
            @retry="reload"
          />
          <CatalogPagination
            v-if="sites.phase === 'ready' && sites.items.length > 0"
            :page="sites.page"
            :limit="sites.limit"
            :total="sites.total"
            :count="sites.items.length"
            :disabled="mutating"
            @page="setPage"
          />
        </TabsContent>
      </div>
    </Tabs>

    <SiteDetailDrawer
      :state="detail"
      :tags="tags.items"
      :categories="categories"
      :saving="mutating"
      :can-return-to-site="canReturnToSite"
      :last-saved-group-id="lastSavedGroupId"
      :refresh="detailRefresh"
      :classification-failure="classificationFailure"
      :favorite-status="favoriteStatus"
      :favorite-pending="favoritePending"
      :sources="sources"
      :policy-version="taxonomy.policyVersion.value"
      :can-write-taxonomy="canManageTaxonomy"
      :can-edit-metadata="canEditMetadata"
      @manage-accounts="openAccountManager($event.siteId, $event.siteName)"
      @favorite-add="addFavorite"
      @favorite-remove="removeFavorite"
      @edit-metadata="onEditMetadata"
      @add-manual="onAddManual"
      @manual-intake="onDrawerManualIntake"
      @open-quality="openQuality(undefined, $event)"
      @imported="onSourceImported"
      @close="closeDetail"
      @show-model="compareFromSite"
      @back-to-site="returnToSite"
      @save-classification="onSaveClassification"
      @reload-detail="refreshDetail"
      @dismiss-failure="dismissClassificationFailure"
      @retry="openSite"
    />

    <Dialog :open="accountSite !== null" @update:open="(open) => { if (!open && !accountManager?.busy) accountSite = null }">
      <DialogContent class="max-h-[90dvh] w-[min(96vw,64rem)] gap-3 overflow-y-auto p-4">
        <DialogTitle>站点账号与连接</DialogTitle>
        <DialogDescription>公共站点资料与每个账号的连接、渠道组及模型报价分别保存。</DialogDescription>
        <SiteAccountManager v-if="accountSite" ref="accountManager" :key="accountSite.id" :site-id="accountSite.id" :site-name="accountSite.name" @access-changed="accessChanged" @open-group="accountSite = null; openRankedGroup($event)" />
        <Button variant="outline" :disabled="accountManager?.busy" @click="accountSite = null">关闭</Button>
      </DialogContent>
    </Dialog>

    <AddSiteDialog
      v-if="!management"
      v-model:open="addOpen"
      :submitting="mutating"
      :error-text="addError"
      @submit="submitAddSite"
    />

    <MetadataEditorDialog
      v-if="metadataTarget"
      :open="true"
      :target="metadataTarget"
      @update:open="!$event && (metadataTarget = null)"
      @saved="onMetadataSaved"
    />

    <ManualCreateDialog
      v-if="manualTarget"
      :open="true"
      :target="manualTarget"
      @update:open="!$event && (manualTarget = null)"
      @created="onManualCreated"
    />

    <TagManagerDialog
      v-model:open="tagOpen"
      :state="tags"
      :submitting="mutating"
      :error-text="tagError"
      @create="submitTag"
      @retry="retryTags"
    />

    <FavoritesDialog
      v-model:open="favoritesOpen"
      :favorites="favorites"
      @open-site="onOpenFavoriteSite"
    />

    <TaxonomyManagerDialog v-model:open="taxonomyOpen" :taxonomy="taxonomy" />

    <!-- 目录模型行的试测入口：与入库规则共用同一后端资格检查。 -->
    <!-- 倍率上限取该线路当前的折算倍率；不参与比较的报价不给上限，由对话框要求管理员补齐。 -->
    <ManualIntakeDialog
      v-if="manualLine"
      :open="manualLine !== null"
      :line-id="manualLine?.id ?? ''"
      :model-name="manualLine?.model_name ?? ''"
      :model-key="manualLine?.model_key ?? ''"
      :max-multiplier="manualMaxMultiplier"
      @update:open="!$event && (manualLine = null)"
    />
  </section>
</template>
