<script setup lang="ts">
import { ref } from 'vue'
import {
  ChevronDown,
  Database,
  Globe,
  LoaderCircle,
  Plus,
  ShieldCheck,
  ShieldOff,
  TriangleAlert,
} from '@lucide/vue'
import { catalogApi, type GroupInfo, type SiteSummary } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { CatalogTab, ListState } from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { authorizationStatus, collectionStatus, quotePrimary, rankLines } from '@/lib/catalog-format'
import type { FavoriteStatus } from '@/composables/useFavorites'
import FavoriteButton from './FavoriteButton.vue'
import SiteIcon from './SiteIcon.vue'
import StatusBadge from './StatusBadge.vue'

// 站点列表：一行一个站点，展开后直接看到「站点 → 分组 → 模型线路」。
// 分组只在用户点开时按站点 ID 读取一次同源详情（与抽屉同一个授权 GET），
// 不预取、不遍历；收录、授权、上架仍然分开显示，不互相推断。

const props = defineProps<{
  state: ListState<SiteSummary>
  tab: Extract<CatalogTab, 'collected' | 'uncollected'>
  hasFilters: boolean
  busy?: boolean
  collectingId?: string | null
  /** 个人收藏状态；不传时不显示收藏按钮。 */
  favoriteStatus?: (siteId: string) => FavoriteStatus
  favoritePending?: ReadonlySet<string>
}>()

const emit = defineEmits<{
  open: [id: string]
  collect: [id: string]
  'favorite-add': [id: string]
  'favorite-remove': [id: string]
  'add-site': []
  'clear-filters': []
  retry: []
}>()

type Peek =
  | { phase: 'loading' }
  | { phase: 'ready'; groups: GroupInfo[] }
  | { phase: 'error' }

const expandedId = ref<string | null>(null)
const peeks = ref<Record<string, Peek>>({})

function hostnameOf(url: string): string {
  try {
    return new URL(url).hostname
  } catch {
    return url
  }
}

function errorCopy() {
  return describeCatalogError(props.state.error)
}

/** 展开/收起：首次展开才读取该站点详情；收起保留结果，避免重复请求。 */
async function toggle(site: SiteSummary) {
  if (expandedId.value === site.id) {
    expandedId.value = null
    return
  }
  expandedId.value = site.id
  if (peeks.value[site.id]) return
  peeks.value = { ...peeks.value, [site.id]: { phase: 'loading' } }
  try {
    const detail = await catalogApi.fetchSite(site.id)
    // 迟到结果只写回对应站点；已收起也不丢，下次展开直接复用。
    peeks.value = { ...peeks.value, [site.id]: { phase: 'ready', groups: detail.groups } }
  } catch {
    peeks.value = { ...peeks.value, [site.id]: { phase: 'error' } }
  }
}

function peekOf(id: string): Peek | null {
  return peeks.value[id] ?? null
}

/** 读取失败后重试：丢弃失败缓存，再按同一站点 ID 读取一次。 */
function retryPeek(site: SiteSummary) {
  const next = { ...peeks.value }
  delete next[site.id]
  peeks.value = next
  expandedId.value = null
  void toggle(site)
}

function groupListed(group: GroupInfo): { listed: number; total: number } {
  return { listed: group.lines.filter((line) => line.listed).length, total: group.lines.length }
}

/** 组内最低可比倍率；没有可比报价时不补 0。 */
function groupMin(group: GroupInfo): string | null {
  const first = rankLines(group.lines)[0]
  if (!first || first.quote.state !== 'comparable') return null
  return quotePrimary(first.quote).value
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
      {{ tab === 'collected' ? '正在载入已收录站点…' : '正在载入未收录站点…' }}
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
        {{ tab === 'collected' ? '还没有已收录站点' : '还没有发现未收录站点' }}
      </p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        {{
          hasFilters
            ? '当前搜索没有命中记录，可以换个关键词或清除筛选。'
            : tab === 'collected'
              ? '添加站点后，它会出现在这里；收录不代表已授权接入。'
              : '公开发现或手动录入的候选站点会出现在这里，收录前不会进入试测或下游。'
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
      <ul class="divide-y overflow-hidden rounded-lg border bg-card">
        <li v-for="site in state.items" :key="site.id">
          <div class="flex flex-wrap items-start gap-x-3 gap-y-2 px-4 py-3">
            <button
              type="button"
              class="group flex min-w-0 flex-1 items-start gap-3 text-left"
              :aria-expanded="expandedId === site.id"
              :aria-controls="`site-groups-${site.id}`"
              :aria-label="`${expandedId === site.id ? '收起' : '展开'} ${site.name} 的分组与线路`"
              @click="toggle(site)"
            >
              <SiteIcon :site-id="site.id" :name="site.name" />
              <span class="min-w-0 flex-1">
                <span class="block truncate text-[13px] font-medium text-foreground">{{ site.name }}</span>
                <span class="block text-[11px] break-all text-muted-foreground">
                  {{ hostnameOf(site.entry_url) }} · {{ site.group_count }} 个分组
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
              <ChevronDown
                class="mt-1 size-4 shrink-0 text-muted-foreground/70 transition-transform"
                :class="expandedId === site.id ? 'rotate-180' : ''"
                aria-hidden="true"
              />
            </button>

            <div class="flex flex-wrap items-center gap-1.5">
              <FavoriteButton
                v-if="favoriteStatus"
                :site-name="site.name"
                :status="favoriteStatus(site.id)"
                :pending="favoritePending?.has(site.id)"
                @add="emit('favorite-add', site.id)"
                @remove="emit('favorite-remove', site.id)"
              />
              <Button variant="outline" size="sm" @click="emit('open', site.id)">打开分组</Button>
              <Button
                v-if="tab === 'uncollected'"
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
                {{ collectingId === site.id ? '收录中' : '收录' }}
              </Button>
            </div>
          </div>

          <div
            v-if="expandedId === site.id"
            :id="`site-groups-${site.id}`"
            class="border-t bg-muted/20 px-4 py-3"
          >
            <p class="mb-2 text-[10px] text-muted-foreground/80">
              展开只读取该站点详情；收录、授权与上架互不推断。
            </p>

            <p
              v-if="peekOf(site.id)?.phase === 'loading'"
              role="status"
              class="flex items-center gap-2 text-xs text-muted-foreground"
            >
              <LoaderCircle class="size-3.5 animate-spin motion-reduce:animate-none" aria-hidden="true" />
              正在读取分组…
            </p>
            <p v-else-if="peekOf(site.id)?.phase === 'error'" class="flex items-center gap-2 text-xs text-muted-foreground">
              暂时读不到分组。
              <Button variant="ghost" size="sm" @click="retryPeek(site)">重试</Button>
            </p>
            <p
              v-else-if="peekOf(site.id)?.phase === 'ready' && (peekOf(site.id) as Extract<Peek, { phase: 'ready' }>).groups.length === 0"
              class="text-xs text-muted-foreground"
            >
              这个站点还没有分组记录。
            </p>
            <div
              v-else-if="peekOf(site.id)?.phase === 'ready'"
              class="grid gap-1.5 lg:grid-cols-2 2xl:grid-cols-3"
            >
              <div
                v-for="group in (peekOf(site.id) as Extract<Peek, { phase: 'ready' }>).groups"
                :key="group.id"
                class="rounded-md border bg-card px-3 py-2"
              >
                <div class="flex flex-wrap items-center justify-between gap-1">
                  <p class="min-w-0 truncate text-xs font-medium">{{ group.name }}</p>
                  <code v-if="group.category_key" class="rounded border border-border bg-muted px-1 py-0.5 text-[10px]">
                    {{ group.category_key }}
                  </code>
                  <span v-else class="rounded border border-dashed px-1 py-0.5 text-[10px] text-muted-foreground">待判断</span>
                </div>
                <p class="mt-0.5 text-[10px] text-muted-foreground tabular-nums">
                  上架 {{ groupListed(group).listed }}/{{ groupListed(group).total }} 条
                  <template v-if="groupMin(group)"> · 最低 {{ groupMin(group) }}</template>
                  <template v-else> · 暂无可比报价</template>
                </p>
                <ul v-if="group.lines.length" class="mt-1 space-y-0.5">
                  <li
                    v-for="line in group.lines.slice(0, 3)"
                    :key="line.id"
                    class="flex items-baseline justify-between gap-2 text-[10px] text-muted-foreground"
                  >
                    <span class="truncate">{{ line.model_name }}</span>
                    <span class="tabular-nums">{{ quotePrimary(line.quote).value ?? '待核对' }}</span>
                  </li>
                  <li v-if="group.lines.length > 3" class="text-[10px] text-muted-foreground/70">
                    还有 {{ group.lines.length - 3 }} 条线路，打开站点详情查看
                  </li>
                </ul>
                <p v-else class="mt-1 text-[10px] text-muted-foreground">没有模型线路。</p>
              </div>
            </div>
          </div>
        </li>
      </ul>
      <p class="text-[11px] text-muted-foreground">
        {{
          tab === 'uncollected'
            ? '收录只保存基础资料与公开快照，不授权、不上架、不提交试测。'
            : '已收录与已授权分开计算；点站点展开看得上架情况，打开详情可编辑分类与来源。'
        }}
      </p>
    </template>
  </div>
</template>
