<script setup lang="ts">
import { computed, ref } from 'vue'
import { ArrowLeft } from '@lucide/vue'
import type { LineItem, QuoteState, TagItem } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { Input } from '@/components/ui/input'
import type { ListState } from '@/composables/useCatalog'
import { quoteStatus } from '@/lib/catalog-format'
import ModelLinesTable from './ModelLinesTable.vue'

// 模型详情：从模型目录进入，退出回到目录本身。
// 数据只来自父级已按 model_key 读到的分页结果：
// - 线路总数用服务端 total，是完整事实；
// - 站点、分组、上架与报价分布只统计本页返回的线路，分页时标题写明“当前页”；
// - 官方参考价、上下文长度、来源类型不在目录接口里，页面不编造，也不拿站点名推断质量。
// 紧凑筛选只过滤当前页的线路，不改变服务端的模型条件、分类与标签筛选。
const props = withDefaults(
  defineProps<{
    state: ListState<LineItem>
    tags: TagItem[]
    modelKey: string
    hasFilters?: boolean
    busy?: boolean
  }>(),
  { hasFilters: false, busy: false },
)

const emit = defineEmits<{
  back: []
  'open-site': [id: string]
  'manual-intake': [line: LineItem]
  'clear-filters': []
  retry: []
}>()

const QUOTE_STATES: QuoteState[] = ['comparable', 'unverified', 'stale', 'incomparable']

const items = computed(() => props.state.items)
const modelName = computed(() => items.value[0]?.model_name ?? props.modelKey)
/** 整模型是否都在这一页：只有这时站点、分组与状态计数才是完整统计。 */
const allLoaded = computed(() => items.value.length > 0 && items.value.length >= props.state.total)
const scopeSuffix = computed(() => (allLoaded.value ? '' : '（当前页）'))
const siteScope = computed(() => (allLoaded.value ? '' : '当前页 '))

const siteCount = computed(() => new Set(items.value.map((line) => line.site_id)).size)
const groupCount = computed(
  () => new Set(items.value.map((line) => `${line.site_id}\u0000${line.group_id}`)).size,
)
const listedCount = computed(() => items.value.filter((line) => line.listed).length)

const quoteCounts = computed(() => {
  const counts: Record<QuoteState, number> = {
    comparable: 0,
    unverified: 0,
    stale: 0,
    incomparable: 0,
  }
  for (const line of items.value) counts[line.quote.state] += 1
  return counts
})

const quoteOptions = computed(() =>
  QUOTE_STATES.filter((state) => quoteCounts.value[state] > 0).map((state) => ({
    state,
    label: quoteStatus(state).text,
    count: quoteCounts.value[state],
  })),
)

/** 来源站点：这是接口里唯一能对应“来源”的字段，按当前页线路数统计。 */
const siteRows = computed(() => {
  const rows = new Map<string, { name: string; count: number }>()
  for (const line of items.value) {
    const row = rows.get(line.site_id)
    if (row) row.count += 1
    else rows.set(line.site_id, { name: line.site_name, count: 1 })
  }
  return [...rows.values()].sort((a, b) => b.count - a.count)
})
const siteSummary = computed(() => {
  const shown = siteRows.value.slice(0, 3).map((row) => `${row.name} ${row.count} 条`)
  const rest = siteRows.value.length - shown.length
  return `${shown.join('、')}${rest > 0 ? ` 等 ${siteRows.value.length} 站` : ''}`
})

// 紧凑筛选：只作用于当前页返回的线路，翻页后按新的一页继续生效。
const search = ref('')
const quoteFilter = ref<QuoteState | 'all'>('all')
const listingFilter = ref<'all' | 'listed' | 'unlisted'>('all')

const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))

const localActive = computed(
  () => search.value.trim() !== '' || quoteFilter.value !== 'all' || listingFilter.value !== 'all',
)

const visibleItems = computed(() => {
  const query = search.value.trim().toLowerCase()
  return items.value.filter((line) => {
    if (quoteFilter.value !== 'all' && line.quote.state !== quoteFilter.value) return false
    if (listingFilter.value === 'listed' && !line.listed) return false
    if (listingFilter.value === 'unlisted' && line.listed) return false
    if (!query) return true
    const haystack = [
      line.model_name,
      line.model_key,
      line.site_name,
      line.group_name,
      line.id,
      ...line.confirmed_tag_keys.map((key) => tagNames.value.get(key) ?? key),
    ]
    return haystack.some((value) => value.toLowerCase().includes(query))
  })
})

const visibleState = computed<ListState<LineItem>>(() => ({ ...props.state, items: visibleItems.value }))

function toggleQuote(state: QuoteState) {
  quoteFilter.value = quoteFilter.value === state ? 'all' : state
}

function toggleListing(value: 'listed' | 'unlisted') {
  listingFilter.value = listingFilter.value === value ? 'all' : value
}

function clearLocal() {
  search.value = ''
  quoteFilter.value = 'all'
  listingFilter.value = 'all'
}

/** 列表里的“清除筛选”先清本页条件；本页没有条件时才交给父级清除目录筛选。 */
function onClearFilters() {
  if (localActive.value) {
    clearLocal()
    return
  }
  emit('clear-filters')
}

const chipClass =
  'inline-flex min-h-9 items-center gap-1.5 rounded-full border border-border bg-card px-3 py-1 text-sm text-foreground transition-colors hover:bg-accent hover:text-accent-foreground aria-pressed:border-primary aria-pressed:bg-accent aria-pressed:text-accent-foreground disabled:pointer-events-none disabled:opacity-60'
</script>

<template>
  <div class="space-y-4">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <button
        type="button"
        class="-ml-1 inline-flex items-center gap-1.5 rounded px-1 py-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
        aria-label="返回模型目录"
        @click="emit('back')"
      >
        <ArrowLeft class="size-3.5" aria-hidden="true" />
        返回模型目录
      </button>
      <p class="text-[11px] text-muted-foreground">共 {{ state.total }} 条线路</p>
    </div>

    <div class="flex flex-wrap items-end justify-between gap-3">
      <div class="min-w-0">
        <div class="flex flex-wrap items-center gap-x-2 gap-y-1">
          <h3 class="text-lg font-semibold">{{ modelName }}</h3>
          <code class="rounded border border-border bg-muted px-1.5 py-0.5 font-mono text-[11px] break-all">{{ modelKey }}</code>
        </div>
        <p class="mt-1 max-w-[720px] text-xs leading-5 text-muted-foreground">
          线路按站点与分组展开，倍率是唯一主值；缺项显示待核对，不补 0，也不参与最低价比较。
        </p>
      </div>
      <HelpTip label="模型详情口径">
        线路总数取服务端分页总数。站点、分组、上架与报价分布只统计当前页返回的线路，分页后随之变化。官方参考价、上下文长度与来源类型不在当前接口返回内，因此不展示；质量只看线路自身的报价状态，不按站点名称推断。
      </HelpTip>
    </div>

    <div
      v-if="state.phase === 'ready' && items.length > 0"
      data-testid="model-detail-overview"
      class="grid gap-x-8 gap-y-4 border-y py-3.5 sm:grid-cols-2 xl:grid-cols-4"
    >
      <div>
        <div class="text-[11px] text-muted-foreground">覆盖</div>
        <p class="mt-1 text-sm">共 {{ state.total }} 条线路</p>
        <p class="text-[11px] text-muted-foreground">{{ siteScope }}{{ siteCount }} 个站点 · {{ groupCount }} 个分组</p>
      </div>

      <div>
        <div class="text-[11px] text-muted-foreground">上架{{ scopeSuffix }}</div>
        <p class="mt-1 text-sm">已上架 {{ listedCount }}</p>
        <p class="text-[11px] text-muted-foreground">未上架 {{ items.length - listedCount }}</p>
      </div>

      <div>
        <div class="text-[11px] text-muted-foreground">报价质量{{ scopeSuffix }}</div>
        <div class="mt-1 flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-muted-foreground">
          <span v-for="option in quoteOptions" :key="option.state">
            {{ option.label }} <span class="tabular-nums text-foreground">{{ option.count }}</span>
          </span>
        </div>
        <p class="mt-0.5 text-[11px] text-muted-foreground">按线路自身的报价状态统计</p>
      </div>

      <div>
        <div class="text-[11px] text-muted-foreground">来源站点{{ scopeSuffix }}</div>
        <p class="mt-1 text-[11px] text-muted-foreground">{{ siteSummary }}</p>
      </div>
    </div>

    <div
      v-if="state.phase === 'ready' && items.length > 0"
      class="space-y-2 rounded-lg border bg-card p-3"
    >
      <div class="flex flex-wrap items-center gap-2">
        <Input
          v-model="search"
          type="search"
          aria-label="在本模型线路中搜索"
          placeholder="搜索站点、分组、线路或标签"
          class="max-w-xs"
          autocomplete="off"
        />
        <span class="text-[11px] text-muted-foreground">已显示 {{ visibleItems.length }} / {{ items.length }} 条</span>
        <Button v-if="localActive" variant="ghost" size="sm" @click="clearLocal">清除本页筛选</Button>
      </div>

      <div class="flex flex-wrap items-center gap-2" role="group" aria-label="按报价状态筛选">
        <span class="text-xs font-medium text-muted-foreground">报价</span>
        <button
          type="button"
          :class="chipClass"
          :aria-pressed="quoteFilter === 'all'"
          aria-label="查看全部报价状态"
          @click="quoteFilter = 'all'"
        >
          全部
        </button>
        <button
          v-for="option in quoteOptions"
          :key="option.state"
          type="button"
          :class="chipClass"
          :aria-pressed="quoteFilter === option.state"
          :aria-label="`只看${option.label}线路`"
          @click="toggleQuote(option.state)"
        >
          {{ option.label }} <span class="tabular-nums text-muted-foreground">{{ option.count }}</span>
        </button>
      </div>

      <div class="flex flex-wrap items-center gap-2" role="group" aria-label="按上架状态筛选">
        <span class="text-xs font-medium text-muted-foreground">上架</span>
        <button
          type="button"
          :class="chipClass"
          :aria-pressed="listingFilter === 'all'"
          aria-label="查看全部上架状态"
          @click="listingFilter = 'all'"
        >
          全部
        </button>
        <button
          type="button"
          :class="chipClass"
          :aria-pressed="listingFilter === 'listed'"
          aria-label="只看已上架线路"
          @click="toggleListing('listed')"
        >
          已上架 <span class="tabular-nums text-muted-foreground">{{ listedCount }}</span>
        </button>
        <button
          type="button"
          :class="chipClass"
          :aria-pressed="listingFilter === 'unlisted'"
          aria-label="只看未上架线路"
          @click="toggleListing('unlisted')"
        >
          未上架 <span class="tabular-nums text-muted-foreground">{{ items.length - listedCount }}</span>
        </button>
      </div>
    </div>

    <ModelLinesTable
      :state="visibleState"
      :tags="tags"
      :has-filters="hasFilters || localActive"
      :busy="busy"
      :model-key="modelKey"
      @open-site="emit('open-site', $event)"
      @manual-intake="emit('manual-intake', $event)"
      @clear-filters="onClearFilters"
      @retry="emit('retry')"
    />

    <p class="text-[11px] leading-5 text-muted-foreground/80">
      点线路标题打开它所在站点的详情；「加入试测」沿用现有的服务端资格检查，只有可入队的线路会创建任务。未提供或未检测的字段显示为缺项，不按 0 处理。
    </p>
  </div>
</template>
