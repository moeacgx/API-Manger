<script setup lang="ts">
import { computed, nextTick, onDeactivated, ref, shallowRef, watch } from 'vue'
import { Layers, LayoutGrid, Pencil, Plus, Star, Users } from '@lucide/vue'
import type { CatalogMetadata, CollectionState, SiteSummary } from '@/api/catalog'
import { isValidSiteId } from '@/api/quality'
import { Button } from '@/components/ui/button'
import type { CatalogController, ListState } from '@/composables/useCatalog'
import type { FavoriteStatus } from '@/composables/useFavorites'
import { authorizationStatus, siteEntryText } from '@/lib/catalog-format'
import CatalogPagination from './CatalogPagination.vue'
import FavoriteButton from './FavoriteButton.vue'
import SiteIcon from './SiteIcon.vue'
import SiteList from './SiteList.vue'
import SiteOperationsDialog from './SiteOperationsDialog.vue'

const props = defineProps<{
  state: ListState<SiteSummary>
  tab: CollectionState
  role?: string | null
  hasFilters: boolean
  busy: boolean
  collect: CatalogController['collectSite']
  collectingId: string | null
  favoriteStatus: (id: string) => FavoriteStatus
  favoritePending: ReadonlySet<string>
}>()
const emit = defineEmits<{
  'favorite-add': [id: string]
  'favorite-remove': [id: string]
  'add-site': []
  'clear-filters': []
  retry: []
  page: [page: number]
  saved: [metadata: CatalogMetadata]
  open: [id: string]
  'open-group': [target: { siteId: string; groupId: string }]
}>()

type Panel = 'groups' | 'accounts' | 'edit'
const compact = ref(false)
const access = ref('')
const starred = ref(false)
const admin = computed(() => props.tab === 'collected' && props.role === 'administrator')
const counts = ref(new Map<string, { total: number; configured: number }>())
const selected = shallowRef<{ site: SiteSummary; panel: Panel } | null>(null)
const refreshing = ref(false)
const library = ref<HTMLElement | null>(null)
let trigger: HTMLElement | null = null
let scrollY = 0

// 服务端只支持按收录范围、关键词分页。额外筛选仅作用于本页，保留原分页总数。
const visible = computed(() => props.state.items.filter(site =>
  (!access.value || site.authorization_state === access.value) &&
  (!starred.value || props.favoriteStatus(site.id) === 'favorited'),
).map(site => ({
  ...site,
  name: site.name?.trim() || '站名待核对',
  entry_url: site.entry_url ?? '',
})))
const pendingFavorites = computed(() => props.state.items.some(site => props.favoriteStatus(site.id) === 'unknown'))
function resetLocal() {
  access.value = ''
  starred.value = false
}
function count(value: unknown) {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value.toLocaleString('zh-CN') : '未知'
}
function open(site: SiteSummary, panel: Panel, event: MouseEvent) {
  if (selected.value || props.collectingId || !isValidSiteId(site.id) || site.collection_state !== props.tab) return
  trigger = event.currentTarget as HTMLElement
  scrollY = window.scrollY
  counts.value.delete(site.id)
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
  counts.value.clear()
  close()
})
watch(() => props.state.items, items => {
  for (const id of counts.value.keys()) {
    if (!items.some(site => site.id === id)) counts.value.delete(id)
  }
})
onDeactivated(() => close(false))
</script>

<template>
  <section ref="library" tabindex="-1" aria-label="站点库" class="@container min-w-0 space-y-3 tabular-nums focus-visible:outline-ring">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h3 class="font-semibold">站点库</h3>
      <div role="group" aria-label="卡片密度" class="flex gap-1 rounded-lg bg-muted p-1">
        <Button v-for="dense in [false, true]" :key="String(dense)" size="sm" variant="ghost"
          class="min-h-8 gap-1.5 px-2.5 py-1 text-xs aria-pressed:bg-card aria-pressed:text-primary aria-pressed:shadow-sm"
          :aria-pressed="compact === dense" @click="compact = dense">
          <Layers v-if="dense" aria-hidden="true" /><LayoutGrid v-else aria-hidden="true" />{{ dense ? '紧凑' : '标准' }}
        </Button>
      </div>
    </div>

    <!-- 复用目录既有的错误提示、重试与空态。弹窗独立于列表重读，保存后不会卸载草稿。 -->
    <SiteList v-if="(state.phase !== 'ready' && !refreshing) || !state.items.length" :state="state" :tab="tab" :has-filters="hasFilters"
      @add-site="emit('add-site')" @retry="emit('retry')" @clear-filters="emit('clear-filters')" />
    <template v-else>
      <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        <select v-if="tab === 'collected'" v-model="access" aria-label="按本页接入状态筛选"
          class="min-h-9 max-w-full rounded-md border bg-card px-2 text-foreground focus-visible:outline-ring">
          <option value="">本页全部接入状态</option>
          <option value="authorized">已授权</option><option value="expired">授权过期</option>
          <option value="unconfigured">未配置接入</option>
        </select>
        <Button size="sm" variant="outline" :aria-pressed="starred" class="text-xs aria-pressed:bg-accent aria-pressed:text-primary" @click="starred = !starred">
          <Star :class="starred ? 'fill-current' : ''" aria-hidden="true" />本页仅收藏
        </Button>
        <span v-if="starred && pendingFavorites">仅显示已确认的收藏，完整列表见「我的收藏」。</span>
        <span v-if="admin">打开站点后显示可见账号数，已配置连接不代表在线。</span>
        <span v-if="tab === 'uncollected'">卡片统计目录分组，公开参考另计。收录后仍需单独授权。</span>
        <span class="ml-auto" role="status">共 {{ state.total }} 个站点 · 本页 {{ state.items.length }} 个<template v-if="access || starred"> · 显示 {{ visible.length }} 个</template></span>
      </div>
      <ul v-if="visible.length" aria-label="站点卡片" data-testid="site-list" class="tiles grid min-w-0" :class="{ compact }" :aria-busy="refreshing">
        <li v-for="site in visible" :key="site.id" class="relative flex min-w-0 flex-col rounded-xl border bg-card transition-shadow hover:border-primary/50 hover:shadow-sm focus-within:border-primary motion-reduce:transition-none">
          <p v-if="!isValidSiteId(site.id) || site.collection_state !== tab" class="p-4 text-sm text-muted-foreground">{{ site.name }} · 站点标识或收录状态待核对</p>
          <template v-else>
          <button type="button" :disabled="!!collectingId" class="group flex min-w-0 flex-1 cursor-pointer flex-col justify-between rounded-t-xl text-left focus-visible:outline-2 focus-visible:outline-ring"
            :class="compact ? 'gap-2 p-3' : 'gap-3.5 p-4'" :data-site-id="site.id" aria-haspopup="dialog"
            :aria-label="`查看 ${site.name} 的分组，${siteEntryText(site.entry_url, true)}，${authorizationStatus(site.authorization_state)?.text ?? '接入状态未知'}`" @click="open(site, 'groups', $event)">
            <span class="flex w-full min-w-0 items-center gap-2.5 pr-8">
              <SiteIcon :site-id="site.id" :name="site.name" :size-class="compact ? 'size-8' : 'size-10'" />
              <span class="min-w-0">
                <strong class="block truncate font-semibold group-hover:text-primary" :class="compact ? 'text-sm' : 'text-base'" :title="site.name">{{ site.name }}</strong>
                <span class="block truncate text-xs text-muted-foreground" :title="siteEntryText(site.entry_url, true)">{{ siteEntryText(site.entry_url, true) }}</span>
              </span>
            </span>
            <span class="flex w-full flex-wrap items-center justify-between gap-1 text-xs text-muted-foreground">
              <span class="inline-flex items-center gap-1.5 font-medium" :class="{ 'text-primary': site.authorization_state === 'authorized', 'text-warning': site.authorization_state === 'expired' }">
                <span class="size-1.5 rounded-full bg-current" />{{ admin && counts.has(site.id) ? '站点' : '' }}{{ authorizationStatus(site.authorization_state)?.text ?? '接入状态未知' }}
              </span>
              <span v-if="tab === 'uncollected'">公开参考</span>
              <span v-else-if="admin && counts.has(site.id)">{{ counts.get(site.id)?.total ? `账号已配置 ${counts.get(site.id)?.configured}/${counts.get(site.id)?.total}` : '暂无账号' }}</span>
              <span v-else>已收录</span>
            </span>
          </button>
          <span class="absolute top-2 right-1.5">
            <FavoriteButton icon-only class="size-9 px-0 text-muted-foreground aria-pressed:text-warning"
              :site-name="site.name" :status="favoriteStatus(site.id)" :pending="favoritePending.has(site.id)"
              @add="emit('favorite-add', site.id)" @remove="emit('favorite-remove', site.id)" />
          </span>
          <div class="rail flex flex-wrap items-center border-t px-1" :class="compact ? 'py-0.5' : 'py-1'">
            <Button variant="ghost" size="sm" :disabled="!!collectingId" aria-haspopup="dialog" :aria-label="`打开 ${site.name} 的分组，目录分组数 ${count(site.group_count)}`" @click="open(site, 'groups', $event)">
              <Layers aria-hidden="true" />分组 <b>{{ count(site.group_count) }}</b>
            </Button>
            <template v-if="admin">
              <Button variant="ghost" size="sm" aria-haspopup="dialog" :aria-label="`${site.name} 账号与接入，账号数 ${count(counts.get(site.id)?.total)}`" @click="open(site, 'accounts', $event)">
                <Users aria-hidden="true" />账号 <b>{{ count(counts.get(site.id)?.total) }}</b>
              </Button>
              <Button variant="ghost" size="sm" aria-haspopup="dialog" :aria-label="`编辑 ${site.name} 资料`" @click="open(site, 'edit', $event)">
                <Pencil aria-hidden="true" />编辑
              </Button>
            </template>
            <Button v-else-if="tab === 'uncollected'" variant="ghost" size="sm" :disabled="busy || !!collectingId" :aria-label="`收录 ${site.name}`" @click="collect(site.id)">
              <Plus aria-hidden="true" />{{ collectingId === site.id ? '收录中…' : '收录' }}
            </Button>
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
      :admin="admin" :collect="collect" :refreshing="refreshing" @close="close()" @detail="showDetail" @saved="refresh" @group-created="refresh()"
      @counts="(id, value) => { if (id === selected?.site.id) counts.set(id, value) }" />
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
