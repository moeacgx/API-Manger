<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import {
  ArrowLeft,
  ChevronRight,
  Database,
  Globe,
  LoaderCircle,
  Plus,
  ShieldCheck,
  ShieldOff,
  TriangleAlert,
} from '@lucide/vue'
import {
  CatalogApiError,
  catalogApi,
  type GroupInfo,
  type ModelLine,
  type SiteDetail,
  type SiteSummary,
} from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { CatalogTab, ListState } from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import {
  authorizationStatus,
  collectionStatus,
  groupRawSources,
  listingCounts,
  quotePrimary,
  rankLines,
  siteEntryText,
} from '@/lib/catalog-format'
import type { FavoriteStatus } from '@/composables/useFavorites'
import FavoriteButton from './FavoriteButton.vue'
import SiteIcon from './SiteIcon.vue'
import StatusBadge from './StatusBadge.vue'
import GroupRawMultiplier from './GroupRawMultiplier.vue'
import GroupRawSources from './GroupRawSources.vue'

// 站点列表 + 站点详情：主从两栏，左边选站点，右边看当前站点的授权、分组与线路。
// 列表只用 GET /catalog/sites 已有的摘要；选中某个站点才按站点 ID 读取一次同源详情
// （与抽屉同一个授权 GET），不预取其它站点、不遍历、不从列表推断授权或上架。
// 窄屏一次只显示一栏：选中进入详情，返回按钮回到列表；两栏都是 min-w-0，不横向溢出。

const props = defineProps<{
  state: ListState<SiteSummary>
  tab: Exclude<CatalogTab, 'models'>
  hasFilters: boolean
  busy?: boolean
  collectingId?: string | null
  /** 个人收藏状态；不传时不显示收藏按钮。 */
  favoriteStatus?: (siteId: string) => FavoriteStatus
  favoritePending?: ReadonlySet<string>
  /**
   * 当前会话角色：变更时作废在途的详情响应，避免旧账号的读取结果落到新角色下。
   * 这里不承载写权限，分类、来源与资料编辑仍在站点详情抽屉里按管理员门禁。
   */
  role?: string | null
  canEditSite?: boolean
}>()

const emit = defineEmits<{
  open: [id: string]
  collect: [id: string]
  'favorite-add': [id: string]
  'favorite-remove': [id: string]
  'manage-accounts': [id: string]
  'edit-site': [id: string]
  'add-site': []
  'clear-filters': []
  retry: []
}>()

type DetailPane =
  | { phase: 'idle' }
  | { phase: 'loading'; id: string }
  | { phase: 'ready'; id: string; detail: SiteDetail }
  | { phase: 'error'; id: string; error: unknown }

const selectedId = ref<string | null>(null)
const pane = ref<DetailPane>({ phase: 'idle' })
// 窄屏视图：false 看列表，true 看详情；lg 以上两栏同时可见，这个标记不参与显示。
const mobilePane = ref(false)

let detailController: AbortController | null = null
// 站点或角色一变就把序号往前推：在途的旧响应回来时对不上，直接丢弃。
let detailSequence = 0

const showDetailPane = computed(() => mobilePane.value && selectedId.value !== null)
const canManageTaxonomy = computed(() => props.role === 'administrator')

function errorCopy() {
  const error = props.state.error
  if (error instanceof CatalogApiError && error.status === 503) {
    if (error.code === 'site_startup_pending') return { title: '目录尚未就绪', detail: '服务正在检查来源登记，请稍后重试。持续出现时请检查 API 启动状态。' }
    if (error.code === 'site_session_unavailable') return { title: '暂时无法核对登录会话', detail: '请重试。持续出现时请检查数据库连接池和会话锁等待。' }
    return { title: '站点列表暂不可用', detail: '请重试。持续出现时请提供出错时间和 HTTP 503 状态，便于核对服务和网关。' }
  }
  return describeCatalogError(props.state.error)
}

/** 清空右侧详情与在途请求：不替换成任何模拟数据，只回到“尚未读取”。 */
function resetPane() {
  detailController?.abort()
  detailController = null
  detailSequence++
  pane.value = { phase: 'idle' }
}

/** 选中站点后读取该站点详情；同一站点重复选中不重复请求。 */
async function select(site: SiteSummary) {
  mobilePane.value = true
  if (selectedId.value === site.id && pane.value.phase !== 'idle') return
  selectedId.value = site.id
  await loadDetail(site.id)
}

async function loadDetail(id: string) {
  const controller = new AbortController()
  detailController?.abort()
  detailController = controller
  const seq = ++detailSequence
  pane.value = { phase: 'loading', id }
  try {
    const detail = await catalogApi.fetchSite(id, { signal: controller.signal })
    // 站点已换、详情被收起或角色变了：这次结果作废，不写回右侧。
    if (seq !== detailSequence) return
    if (detail.site?.id !== id) throw new CatalogApiError('invalid_response')
    pane.value = { phase: 'ready', id, detail }
  } catch (error) {
    if (seq !== detailSequence) return
    if (error instanceof CatalogApiError && error.kind === 'cancelled') return
    pane.value = { phase: 'error', id, error }
  }
}

function retrySelected() {
  const id = selectedId.value
  if (id) void loadDetail(id)
}

/** 窄屏返回列表：收起详情、丢弃在途请求，再点站点时按同一规则重新读取。 */
function backToList() {
  resetPane()
  selectedId.value = null
  mobilePane.value = false
}

// 角色变更：在途响应一律作废，避免旧角色的读取结果落在新角色下；
// 详情含账号归档投影，角色变化后清空，等待同源后端重新授权读取。
watch(
  () => props.role,
  () => {
    resetPane()
  },
)

// 列表重读后选中的站点不在当前页（收录后换了页签、筛选或搜索命中变化）：收起详情，
// 不继续显示一个已经不在列表里的站点。
watch(
  () => props.state,
  (state) => {
    if (state.phase !== 'ready' || selectedId.value === null) return
    if (state.items.some((site) => site.id === selectedId.value)) return
    backToList()
  },
)

const selectedSummary = computed<SiteSummary | null>(() => {
  if (selectedId.value === null) return null
  const fromList = props.state.items.find((site) => site.id === selectedId.value)
  if (fromList) return fromList
  return pane.value.phase === 'ready' ? pane.value.detail.site : null
})
const paneGroups = computed<GroupInfo[]>(() =>
  pane.value.phase === 'ready' ? pane.value.detail.groups : [],
)
const paneListing = computed(() => listingCounts(paneGroups.value.flatMap((group) => group.lines)))
const rawSources = computed(() => groupRawSources(paneGroups.value))

/** 站点内最低可比倍率；没有可比报价时留空，不补 0。 */
const paneMin = computed(() => {
  const first = rankLines(paneGroups.value.flatMap((group) => group.lines))[0]
  if (!first || first.quote.state !== 'comparable') return null
  return quotePrimary(first.quote).value
})

function groupListed(group: GroupInfo): { listed: number; total: number } {
  return listingCounts(group.lines)
}

/** 分组内最低可比倍率；没有可比报价时不补 0。 */
function groupMin(group: GroupInfo): string | null {
  const first = rankLines(group.lines)[0]
  if (!first || first.quote.state !== 'comparable') return null
  return quotePrimary(first.quote).value
}

function lineQuote(line: ModelLine): { value: string | null; gap: string | null } {
  return quotePrimary(line.quote)
}

function paneErrorCopy() {
  return describeCatalogError(pane.value.phase === 'error' ? pane.value.error : null)
}
</script>

<template>
  <div :aria-busy="state.phase === 'loading'" class="space-y-3">
    <p v-if="state.phase === 'idle'" class="rounded-lg border bg-card p-4 text-sm">
      尚未读取：这里显示同源后端返回的站点。
    </p>

    <div
      v-else-if="state.phase === 'loading'"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-4 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      {{ tab === 'all' ? '正在载入全部站点…' : tab === 'collected' ? '正在载入已收录站点…' : '正在载入未收录站点…' }}
    </div>

    <Alert v-else-if="state.phase === 'error'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isRetryable(state.error)">
          <Button variant="outline" size="sm" class="mt-2" @click="emit('retry')">重试</Button>
        </div>
      </div>
    </Alert>

    <div
      v-else-if="state.items.length === 0"
      class="rounded-lg border border-dashed bg-card p-8 text-center"
    >
      <p class="font-medium text-foreground">
        {{ tab === 'all' ? '暂无站点' : tab === 'collected' ? '还没有已收录站点' : '还没有发现未收录站点' }}
      </p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        {{
          hasFilters
            ? '当前搜索没有命中记录，可以换个关键词或清除筛选。'
            : tab === 'collected'
              ? '请在未收录站点中选择账号并保存登录信息。'
              : '公开发现或手动登记的站点可以在这里查看。'
        }}
      </p>
      <div class="mt-4 flex flex-wrap justify-center gap-2">
        <Button variant="outline" @click="emit('add-site')">
          <Plus aria-hidden="true" />
          添加站点
        </Button>
        <Button v-if="hasFilters" variant="ghost" @click="emit('clear-filters')">清除筛选</Button>
      </div>
    </div>

    <template v-else>
      <div class="grid min-w-0 gap-4 lg:grid-cols-[minmax(0,20rem)_minmax(0,1fr)]">
        <!-- 左栏：站点列表。选中只是视图状态，不改变收录或授权。 -->
        <section
          aria-label="站点列表"
          data-testid="site-list"
          class="min-w-0"
          :class="showDetailPane ? 'hidden lg:block' : ''"
        >
          <div class="flex items-baseline justify-between gap-2 px-1 pb-2">
            <h3 class="text-xs font-semibold text-foreground">
              站点库
              <span class="font-normal tabular-nums text-muted-foreground">本页 {{ state.items.length }} / 共 {{ state.total }}</span>
            </h3>
            <span class="text-[11px] text-muted-foreground">
              {{ tab === 'all' ? '全部' : tab === 'collected' ? '已收录' : '未收录' }}
            </span>
          </div>

          <ul
            class="divide-y overflow-hidden rounded-lg border bg-card lg:sticky lg:top-4 lg:max-h-[calc(100dvh-9rem)] lg:overflow-y-auto"
          >
            <li v-for="site in state.items" :key="site.id" class="min-w-0">
              <div
                class="flex min-w-0 flex-col gap-1.5 px-3 py-2.5"
                :class="selectedId === site.id ? 'bg-muted/60' : ''"
              >
                <button
                  type="button"
                  class="flex min-w-0 items-start gap-2.5 text-left"
                  :aria-pressed="selectedId === site.id"
                  :aria-label="`选择站点 ${site.name}`"
                  @click="select(site)"
                >
                  <SiteIcon :site-id="site.id" :name="site.name" />
                  <span class="min-w-0 flex-1">
                    <span class="block truncate text-[13px] font-medium text-foreground">
                      {{ site.name }}
                    </span>
                    <span class="block text-[11px] break-all text-muted-foreground">
                      {{ siteEntryText(site.entry_url, true) }} · {{ site.group_count }} 个分组
                    </span>
                    <span class="mt-1 flex flex-wrap items-center gap-1.5">
                      <StatusBadge
                        :tone="collectionStatus(site.collection_state).tone"
                        :icon="site.collection_state === 'collected' ? Database : Globe"
                      >
                        {{ collectionStatus(site.collection_state).text }}
                      </StatusBadge>
                      <StatusBadge
                        :tone="authorizationStatus(site.authorization_state).tone"
                        :icon="
                          site.authorization_state === 'authorized'
                            ? ShieldCheck
                            : site.authorization_state === 'expired'
                              ? TriangleAlert
                              : ShieldOff
                        "
                      >
                        {{ authorizationStatus(site.authorization_state).text }}
                      </StatusBadge>
                    </span>
                  </span>
                  <ChevronRight
                    class="mt-1 size-4 shrink-0 text-muted-foreground/70 lg:hidden"
                    aria-hidden="true"
                  />
                </button>

                <div class="flex min-w-0 flex-wrap items-center gap-1.5">
                  <FavoriteButton
                    v-if="favoriteStatus"
                    :site-name="site.name"
                    :status="favoriteStatus(site.id)"
                    :pending="favoritePending?.has(site.id)"
                    @add="emit('favorite-add', site.id)"
                    @remove="emit('favorite-remove', site.id)"
                  />
                  <Button variant="outline" size="sm" @click="emit('open', site.id)">打开分组</Button>
                  <Button v-if="site.collection_state === 'collected' && canEditSite" variant="outline" size="sm" @click="emit('edit-site', site.id)">编辑资料</Button>
                  <Button v-if="site.collection_state === 'collected' && canManageTaxonomy" variant="outline" size="sm" @click="emit('manage-accounts', site.id)">账号 / 接入</Button>
                  <Button
                    v-if="site.collection_state === 'uncollected' && canManageTaxonomy"
                    size="sm"
                    :disabled="busy || collectingId === site.id"
                    @click="emit('collect', site.id)"
                  >
                    <LoaderCircle
                      v-if="collectingId === site.id"
                      class="size-4 animate-spin motion-reduce:animate-none"
                      aria-hidden="true"
                    />
                    <Plus v-else aria-hidden="true" />
                    配置登录并收录
                  </Button>
                </div>
              </div>
            </li>
          </ul>

          <p class="mt-2 px-1 text-[11px] text-muted-foreground">
            {{
              tab === 'uncollected'
                ? '至少一个可见账号已保存登录信息即为已收录。'
                : '选中站点后右侧才读取该站点详情。'
            }}
          </p>
        </section>

        <!-- 右栏：当前选中站点的授权、分组与线路。没有选中时给出只读提示。 -->
        <section
          aria-label="站点详情"
          data-testid="site-detail-pane"
          class="min-w-0 rounded-lg border bg-card"
          :class="showDetailPane ? '' : 'hidden lg:block'"
        >
          <div v-if="selectedSummary" class="flex min-w-0 flex-col gap-3 border-b px-4 py-3">
            <div class="flex min-w-0 flex-wrap items-start justify-between gap-2">
              <div class="flex min-w-0 items-start gap-2.5">
                <SiteIcon :site-id="selectedSummary.id" :name="selectedSummary.name" />
                <div class="min-w-0">
                  <h3 class="truncate text-sm font-semibold text-foreground">
                    {{ selectedSummary.name }}
                  </h3>
                  <p class="text-[11px] break-all text-muted-foreground">
                    {{ siteEntryText(selectedSummary.entry_url, true) }}
                  </p>
                  <div class="mt-1 flex flex-wrap items-center gap-1.5">
                    <StatusBadge :tone="collectionStatus(selectedSummary.collection_state).tone">
                      {{ collectionStatus(selectedSummary.collection_state).text }}
                    </StatusBadge>
                    <StatusBadge :tone="authorizationStatus(selectedSummary.authorization_state).tone">
                      {{ authorizationStatus(selectedSummary.authorization_state).text }}
                    </StatusBadge>
                  </div>
                </div>
              </div>
              <div class="flex flex-wrap items-center gap-1.5">
                <Button
                  variant="ghost"
                  size="sm"
                  class="lg:hidden"
                  aria-label="返回站点列表"
                  @click="backToList"
                >
                  <ArrowLeft aria-hidden="true" />
                  返回列表
                </Button>
                <FavoriteButton
                  v-if="favoriteStatus"
                  :site-name="selectedSummary.name"
                  :status="favoriteStatus(selectedSummary.id)"
                  :pending="favoritePending?.has(selectedSummary.id)"
                  @add="emit('favorite-add', selectedSummary.id)"
                  @remove="emit('favorite-remove', selectedSummary.id)"
                />
                <Button variant="outline" size="sm" @click="emit('open', selectedSummary.id)">
                  打开分组
                </Button>
                <Button
                  v-if="selectedSummary.collection_state === 'uncollected' && canManageTaxonomy"
                  size="sm"
                  :disabled="busy || collectingId === selectedSummary.id"
                  @click="emit('collect', selectedSummary.id)"
                >
                  <LoaderCircle
                    v-if="collectingId === selectedSummary.id"
                    class="size-4 animate-spin motion-reduce:animate-none"
                    aria-hidden="true"
                  />
                  <Plus v-else aria-hidden="true" />
                  配置登录并收录
                </Button>
              </div>
            </div>
            <p class="text-[11px] text-muted-foreground">
              登录信息决定收录。收藏只属于当前用户，上架和授权需单独核对。
            </p>
          </div>

          <div class="space-y-5 px-4 py-3">
            <p v-if="!selectedSummary" class="text-sm text-muted-foreground">
              从左侧选择一个站点。这里只显示该站点的授权、分组与线路，选中前不读取任何站点详情。
            </p>

            <template v-else>
              <p
                v-if="pane.phase === 'loading'"
                role="status"
                class="flex items-center gap-2 text-sm text-muted-foreground"
              >
                <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
                正在读取站点详情…
              </p>

              <Alert v-else-if="pane.phase === 'error'" variant="destructive">
                <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
                <div class="grid gap-1">
                  <AlertTitle>{{ paneErrorCopy().title }}</AlertTitle>
                  <AlertDescription>{{ paneErrorCopy().detail }}</AlertDescription>
                  <div>
                    <Button variant="outline" size="sm" class="mt-2" @click="retrySelected">重试</Button>
                  </div>
                </div>
              </Alert>

              <div v-else-if="pane.phase === 'idle'" class="flex flex-wrap items-center gap-2">
                <p class="text-sm text-muted-foreground">
                  详情尚未读取：角色或站点已变更，之前的读取结果不再采用。
                </p>
                <Button variant="outline" size="sm" @click="retrySelected">读取详情</Button>
              </div>

              <template v-else>
                <section aria-labelledby="site-status-title">
                  <h4 id="site-status-title" class="text-xs font-semibold text-foreground">
                    授权与收录
                  </h4>
                  <dl
                    class="mt-2 grid grid-cols-[minmax(0,6rem)_minmax(0,1fr)] gap-x-3 gap-y-1.5 rounded-md border bg-background p-3 text-xs"
                  >
                    <dt class="text-muted-foreground">授权</dt>
                    <dd>{{ authorizationStatus(selectedSummary.authorization_state).text }}</dd>
                    <dt class="text-muted-foreground">收录</dt>
                    <dd>{{ collectionStatus(selectedSummary.collection_state).text }}</dd>
                    <dt class="text-muted-foreground">上架线路</dt>
                    <dd class="tabular-nums">
                      已上架 {{ paneListing.listed }}/{{ paneListing.total }} 条
                    </dd>
                    <dt class="text-muted-foreground">最低可比倍率</dt>
                    <dd class="tabular-nums">{{ paneMin ?? '暂无可比报价' }}</dd>
                    <dt class="text-muted-foreground">入口</dt>
                    <dd class="break-all">{{ siteEntryText(selectedSummary.entry_url) }}</dd>
                  </dl>
                  <p class="mt-1.5 text-[11px] text-muted-foreground">
                    这些值来自该站点的目录详情；没有的字段显示待核对，不补官方参考价或监测数据。
                  </p>
                </section>

                <section aria-labelledby="site-groups-title">
                  <div class="flex flex-wrap items-baseline justify-between gap-2">
                    <h4 id="site-groups-title" class="text-xs font-semibold text-foreground">
                      分组（{{ paneGroups.length }}）
                    </h4>
                    <span class="text-[11px] text-muted-foreground">原站名称保持原样</span>
                  </div>

                  <GroupRawSources :sources="rawSources" />
                  <ul v-if="paneGroups.length" class="mt-2 space-y-2">
                    <li
                      v-for="group in paneGroups"
                      :key="group.id"
                      class="rounded-md border bg-background p-3"
                    >
                      <div class="flex flex-wrap items-baseline justify-between gap-1.5">
                        <p class="min-w-0 truncate text-xs font-medium text-foreground">
                          {{ group.name }}
                        </p>
                        <div class="flex items-center gap-1.5">
                          <code
                            v-if="group.category_key"
                            class="rounded border border-border bg-muted px-1 py-0.5 text-[10px]"
                          >
                            {{ group.category_key }}
                          </code>
                          <span
                            v-else
                            class="rounded border border-dashed px-1 py-0.5 text-[10px] text-muted-foreground"
                          >
                            待判断
                          </span>
                          <span class="text-[10px] tabular-nums text-muted-foreground">
                            上架 {{ groupListed(group).listed }}/{{ groupListed(group).total }} 条
                          </span>
                        </div>
                      </div>
                      <GroupRawMultiplier :group="group" :sources="rawSources" />
                      <p v-if="group.lines.length" class="mt-0.5 text-[10px] text-muted-foreground">
                        <template v-if="groupMin(group)">最低 {{ groupMin(group) }}</template>
                        <template v-else>暂无可比报价</template>
                      </p>

                      <ul v-if="group.lines.length" class="mt-1.5 divide-y">
                        <li
                          v-for="line in group.lines"
                          :key="line.id"
                          class="flex min-w-0 items-baseline justify-between gap-2 py-1 text-[11px]"
                        >
                          <span class="min-w-0 truncate text-foreground">{{ line.model_name }}</span>
                          <span class="shrink-0 tabular-nums">
                            <span v-if="lineQuote(line).value" class="text-foreground">
                              {{ lineQuote(line).value }}
                            </span>
                            <span v-else class="text-muted-foreground">{{ lineQuote(line).gap }}</span>
                          </span>
                          <span class="shrink-0 text-[10px] text-muted-foreground">
                            {{ line.listed ? '已上架' : '未上架' }}
                          </span>
                        </li>
                      </ul>
                    </li>
                  </ul>
                  <p v-else class="mt-2 text-sm text-muted-foreground">这个站点还没有分组记录。</p>
                </section>

                <p class="text-[11px] text-muted-foreground">
                  {{
                    canManageTaxonomy
                      ? '分类、来源与资料编辑在站点详情里进行；这里只读。'
                      : '只读视图：分类、来源与资料编辑由管理员在站点详情里维护。'
                  }}
                </p>
              </template>
            </template>
          </div>
        </section>
      </div>
    </template>
  </div>
</template>
