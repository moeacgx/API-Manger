<script setup lang="ts">
import { computed, nextTick, onDeactivated, ref, shallowRef, watch } from 'vue'
import { Layers, LayoutGrid, Pencil, Star, Users } from '@lucide/vue'
import type { CatalogMetadata, CollectionState, SiteSummary } from '@/api/catalog'
import { isValidSiteId } from '@/api/quality'
import { Button } from '@/components/ui/button'
import type { ListState } from '@/composables/useCatalog'
import type { FavoriteStatus } from '@/composables/useFavorites'
import { collectionStatus, siteEntryText } from '@/lib/catalog-format'
import CatalogPagination from './CatalogPagination.vue'
import FavoriteButton from './FavoriteButton.vue'
import SiteIcon from './SiteIcon.vue'
import SiteList from './SiteList.vue'
import SiteOperationsDialog from './SiteOperationsDialog.vue'

const props = defineProps<{
  state: ListState<SiteSummary>
  tab: CollectionState | 'all'
  role?: string | null
  hasFilters: boolean
  busy: boolean
  favoriteStatus: (id: string) => FavoriteStatus
  favoritePending: ReadonlySet<string>
}>()
const emit = defineEmits<{
  'favorite-add': [id: string]
  'favorite-remove': [id: string]
  'add-site': []
  'clear-filters': []
  retry: []
  'access-changed': [siteId: string]
  page: [page: number]
  saved: [metadata: CatalogMetadata]
  open: [id: string]
  'open-group': [target: { siteId: string; groupId: string }]
}>()

type Panel = 'groups' | 'accounts' | 'edit'
const compact = ref(false)
const starred = ref(false)
const admin = computed(() => props.role === 'administrator')
const selected = shallowRef<{ site: SiteSummary; panel: Panel } | null>(null)
const refreshing = ref(false)
const library = ref<HTMLElement | null>(null)
let trigger: HTMLElement | null = null
let scrollY = 0

// 服务端只支持按收录范围、关键词分页。额外筛选仅作用于本页，保留原分页总数。
const visible = computed(() => props.state.items.filter(site =>
  (props.tab === 'all' || site.collection_state === props.tab)
  && (!starred.value || props.favoriteStatus(site.id) === 'favorited'),
).map(site => ({
  ...site,
  name: site.name?.trim() || '站名待核对',
  entry_url: site.entry_url ?? '',
})))
const pendingFavorites = computed(() => props.state.items.some(site => props.favoriteStatus(site.id) === 'unknown'))
function resetLocal() {
  starred.value = false
}
function count(value: unknown) {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value.toLocaleString('zh-CN') : '未知'
}
function open(site: SiteSummary, panel: Panel, event: MouseEvent) {
  if (selected.value || !isValidSiteId(site.id) || (props.tab !== 'all' && site.collection_state !== props.tab)) return
  trigger = event.currentTarget as HTMLElement
  scrollY = window.scrollY
  selected.value = { site, panel }
}
function close(restore = true) {
  const previous = selected.value
  if (!previous) return
  selected.value = null
  const button = trigger
  trigger = null
  if (!restore) return
  void nextTick(() => {
    if (selected.value || !library.value?.isConnected) return
    const card = [...library.value.querySelectorAll<HTMLElement>('[data-site-id]')]
      .find(el => el.dataset.siteId === previous.site.id)
    const target = button?.isConnected && !button.matches(':disabled') ? button : card ?? library.value
    if (window.scrollY !== scrollY) window.scrollTo({ top: scrollY, behavior: 'instant' })
    target.focus({ preventScroll: true })
  })
}
function refresh(metadata?: CatalogMetadata) {
  refreshing.value = true
  if (metadata) emit('saved', metadata)
  else emit('retry')
}
function accessChanged() {
  if (!selected.value) return
  refreshing.value = true
  emit('access-changed', selected.value.site.id)
}
watch(() => props.state, state => {
  if (state.phase !== 'loading') refreshing.value = false
})
function showDetail(groupId?: string) {
  const siteId = selected.value?.site.id
  if (!siteId) return
  close(false)
  if (groupId) emit('open-group', { siteId, groupId })
  else emit('open', siteId)
}
watch(() => props.tab, resetLocal)
watch([() => props.role, () => props.tab], () => {
  close()
})
onDeactivated(() => close(false))
</script>

<template>
  <section ref="library" tabindex="-1" aria-label="站点库" class="@container min-w-0 space-y-3 tabular-nums focus-visible:outline-ring">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h3 class="font-semibold">{{ tab === 'collected' ? '已收录站点' : '站点库' }}</h3>
      <div role="group" aria-label="卡片密度" class="flex gap-1 rounded-lg bg-muted p-1">
        <Button v-for="dense in [false, true]" :key="String(dense)" size="sm" variant="ghost"
          class="min-h-8 gap-1.5 px-2.5 py-1 text-xs aria-pressed:bg-card aria-pressed:text-primary aria-pressed:shadow-sm"
          :aria-pressed="compact === dense" @click="compact = dense">
          <Layers v-if="dense" aria-hidden="true" /><LayoutGrid v-else aria-hidden="true" />{{ dense ? '紧凑' : '标准' }}
        </Button>
      </div>
    </div>

    <!-- 复用目录既有的错误提示、重试与空态。弹窗独立于列表重读，保存后不会卸载草稿。 -->
    <div v-if="tab === 'collected' && state.phase === 'ready' && !state.items.length"
      role="status" class="space-y-2 rounded-lg border border-dashed bg-card p-8 text-center">
      <template v-if="hasFilters">
        <p>没有匹配的已收录站点</p>
        <Button variant="outline" size="sm" @click="emit('clear-filters')">清除筛选</Button>
      </template>
      <template v-else>
        <p class="font-medium">还没有已收录站点</p>
        <p class="text-sm text-muted-foreground">在「渠道与分组 → 全部站点」选择站点，点击「收录」并保存账号登录信息。</p>
      </template>
    </div>
    <SiteList v-else-if="(state.phase !== 'ready' && !refreshing) || !state.items.length" :state="state" :tab="tab" :has-filters="hasFilters"
      @add-site="emit('add-site')" @retry="emit('retry')" @clear-filters="emit('clear-filters')" />
    <template v-else>
      <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        <Button size="sm" variant="outline" :aria-pressed="starred" class="text-xs aria-pressed:bg-accent aria-pressed:text-primary" @click="starred = !starred">
          <Star :class="starred ? 'fill-current' : ''" aria-hidden="true" />本页仅收藏
        </Button>
        <span v-if="starred && pendingFavorites">仅显示已确认的收藏，完整列表见「我的收藏」。</span>
        <span v-if="tab === 'all'">至少一个可见账号已保存登录信息即为已收录。</span>
        <span class="ml-auto" role="status">共 {{ state.total }} 个站点 · 本页 {{ state.items.length }} 个<template v-if="starred"> · 显示 {{ visible.length }} 个</template></span>
      </div>
      <ul v-if="visible.length" aria-label="站点卡片" data-testid="site-list" class="tiles grid min-w-0" :class="{ compact }" :aria-busy="refreshing">
        <li v-for="site in visible" :key="site.id" class="relative flex min-w-0 flex-col rounded-xl border bg-card transition-shadow hover:border-primary/50 hover:shadow-sm focus-within:border-primary motion-reduce:transition-none">
          <p v-if="!isValidSiteId(site.id) || !['collected', 'uncollected'].includes(site.collection_state) || (tab !== 'all' && site.collection_state !== tab)" class="p-4 text-sm text-muted-foreground">{{ site.name }} · 站点标识或收录状态待核对</p>
          <template v-else>
          <button type="button" class="group flex min-w-0 flex-1 cursor-pointer flex-col justify-between rounded-t-xl text-left focus-visible:outline-2 focus-visible:outline-ring"
            :class="compact ? 'gap-2 p-3' : 'gap-3.5 p-4'" :data-site-id="site.id" aria-haspopup="dialog"
            :aria-label="`查看 ${site.name} 的分组，${siteEntryText(site.entry_url, true)}，${collectionStatus(site.collection_state).text}`" @click="open(site, 'groups', $event)">
            <span class="flex w-full min-w-0 items-center gap-2.5 pr-8">
              <SiteIcon :site-id="site.id" :name="site.name" :size-class="compact ? 'size-8' : 'size-10'" />
              <span class="min-w-0">
                <strong class="block truncate font-semibold group-hover:text-primary" :class="compact ? 'text-sm' : 'text-base'" :title="site.name">{{ site.name }}</strong>
                <span class="block truncate text-xs text-muted-foreground" :title="siteEntryText(site.entry_url, true)">{{ siteEntryText(site.entry_url, true) }}</span>
              </span>
            </span>
            <span class="flex w-full flex-wrap items-center justify-between gap-1 text-xs text-muted-foreground">
              <span class="inline-flex items-center gap-1.5 font-medium" :class="{ 'text-primary': site.collection_state === 'collected' }">
                <span class="size-1.5 rounded-full bg-current" />{{ collectionStatus(site.collection_state).text }}
              </span>
              <span v-if="admin && site.collection_state === 'collected'">已保存登录 {{ count(site.configured_count) }} 个账号</span>
              <span v-else-if="admin">账号 {{ count(site.account_count) }}</span>
            </span>
          </button>
          <span class="absolute top-2 right-1.5">
            <FavoriteButton icon-only class="size-9 px-0 text-muted-foreground aria-pressed:text-warning"
              :site-name="site.name" :status="favoriteStatus(site.id)" :pending="favoritePending.has(site.id)"
              @add="emit('favorite-add', site.id)" @remove="emit('favorite-remove', site.id)" />
          </span>
          <div class="rail flex flex-wrap items-center border-t px-1" :class="compact ? 'py-0.5' : 'py-1'">
            <Button variant="ghost" size="sm" aria-haspopup="dialog" :aria-label="`打开 ${site.name} 的分组，目录分组数 ${count(site.group_count)}`" @click="open(site, 'groups', $event)">
              <Layers aria-hidden="true" />分组 <b>{{ count(site.group_count) }}</b>
            </Button>
            <template v-if="admin">
              <Button variant="ghost" size="sm" aria-haspopup="dialog" :aria-label="`${site.name} ${site.collection_state === 'collected' ? '账号与接入' : '配置登录并收录'}，账号数 ${count(site.account_count)}`" @click="open(site, 'accounts', $event)">
                <Users aria-hidden="true" />{{ site.collection_state === 'collected' ? '账号' : '收录' }} <b v-if="site.collection_state === 'collected'">{{ count(site.account_count) }}</b>
              </Button>
              <Button variant="ghost" size="sm" aria-haspopup="dialog" :aria-label="`编辑 ${site.name} 资料`" @click="open(site, 'edit', $event)">
                <Pencil aria-hidden="true" />编辑
              </Button>
            </template>
          </div>
          </template>
        </li>
      </ul>
      <div v-else class="rounded-lg border border-dashed p-6 text-center text-sm">
        本页没有符合条件的站点。<Button size="sm" variant="outline" @click="resetLocal">清空本页筛选</Button>
      </div>
    </template>
    <CatalogPagination v-if="(state.phase === 'ready' || refreshing) && (state.items.length || state.page > 1)"
      :page="state.page" :limit="state.limit" :total="state.total" :count="state.items.length" :disabled="busy || refreshing" @page="emit('page', $event)" />

    <SiteOperationsDialog v-if="selected" :key="selected.site.id" :site="selected.site" :initial-panel="selected.panel"
      :admin="admin" :refreshing="refreshing" @close="close()" @detail="showDetail" @saved="refresh" @group-created="refresh()"
      @access-changed="accessChanged" />
  </section>
</template>

<style scoped>
.tiles { grid-template-columns: repeat(var(--columns, 1), minmax(0, 1fr)); gap: 14px; }
.tiles.compact { gap: 10px; }
.rail :deep(button) { flex: 1 1 auto; gap: 4px; padding-inline: 4px; font-size: 12px; }
.compact .rail :deep(button) { min-height: 32px; }
.compact .rail :deep(svg) { display: none; }
@container (width > 445px) { .tiles { --columns: 2; } }
@container (445px < width <= 570px) { .rail :deep(svg) { display: none; } }
@container (width >= 790px) { .tiles { --columns: 3; } }
@container (width >= 1090px) { .tiles { --columns: 4; } }
@container (width >= 1450px) { .tiles { --columns: 5; } }
@container (width >= 580px) { .tiles.compact { --columns: 3; } }
@container (width >= 935px) { .tiles.compact { --columns: 4; } }
@container (width >= 1190px) { .tiles.compact { --columns: 5; } }
@container (width >= 1500px) { .tiles.compact { --columns: 6; } }
@media (pointer: coarse) { .tiles .rail :deep(button) { min-height: 44px; } }
</style>
