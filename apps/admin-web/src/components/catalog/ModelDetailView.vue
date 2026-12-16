<script setup lang="ts">
import { computed, ref } from 'vue'
import { ArrowLeft } from '@lucide/vue'
import type { LineItem, TagItem } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { Input } from '@/components/ui/input'
import type { ListState } from '@/composables/useCatalog'
import ModelLinesTable from './ModelLinesTable.vue'

// 模型详情：从模型目录进入，退出回到目录本身。
// 数据只来自父级已按 model_key 读到的分页结果：
// - 覆盖按站点 ID + 分组 ID 去重统计，不用接口返回的记录条数冒充分组数；
// - 上架按报价记录计数，分页时写明“当前页”；
// - 官方参考价、上下文长度、来源类型不在目录接口里，页面不编造，也不拿站点名推断质量。
// 紧凑筛选只过滤当前页的记录，不改变服务端的模型条件、分类与标签筛选。
const props = withDefaults(
  defineProps<{
    state: ListState<LineItem>
    tags: TagItem[]
    modelKey: string
    returnToSite?: boolean
    hasFilters?: boolean
    busy?: boolean
  }>(),
  { hasFilters: false, busy: false },
)

const emit = defineEmits<{
  back: []
  'open-site': [id: string]
  'manual-intake': [line: LineItem]
  'open-quality': [line: LineItem]
  'clear-filters': []
  retry: []
}>()

const items = computed(() => props.state.items)
const modelName = computed(() => items.value[0]?.model_name ?? props.modelKey)
/** 整模型是否都在这一页：只有这时覆盖与上架计数才是完整统计。 */
const allLoaded = computed(() => items.value.length > 0 && items.value.length >= props.state.total)
const scopeSuffix = computed(() => (allLoaded.value ? '' : '（当前页）'))
const siteScope = computed(() => (allLoaded.value ? '' : '当前页 '))

// 紧凑筛选：只作用于当前页返回的记录，翻页后按新的一页继续生效。
const search = ref('')
const listingFilter = ref<'all' | 'listed' | 'unlisted'>('all')

const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))

const localActive = computed(
  () => search.value.trim() !== '' || listingFilter.value !== 'all',
)

const visibleItems = computed(() => {
  const query = search.value.trim().toLowerCase()
  return items.value.filter((line) => {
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

// 覆盖只认去重后的站点与分组：同一站点的同一分组无论有多少条报价记录都只算一个分组，
// 接口返回的记录条数不会被当成组数。本页筛选生效时，覆盖跟着筛选结果走。
const coverageItems = computed(() => (localActive.value ? visibleItems.value : items.value))
const siteCount = computed(() => new Set(coverageItems.value.map((line) => line.site_id)).size)
const groupCount = computed(
  () => new Set(coverageItems.value.map((line) => `${line.site_id}\u0000${line.group_id}`)).size,
)
const coverageScope = computed(() => {
  if (localActive.value) return allLoaded.value ? '筛选结果 ' : '当前页筛选结果 '
  return siteScope.value
})

/** 上架按记录计数，保留下架记录也能被单独筛出的原有行为。 */
const listedCount = computed(() => items.value.filter((line) => line.listed).length)

/** 来源站点：接口里唯一能对应“来源”的字段，按首次出现顺序列出当前页站点名。 */
const siteRows = computed(() => {
  const rows = new Map<string, string>()
  for (const line of items.value) {
    if (!rows.has(line.site_id)) rows.set(line.site_id, line.site_name)
  }
  return [...rows.values()]
})
const siteSummary = computed(() => {
  const shown = siteRows.value.slice(0, 3)
  const rest = siteRows.value.length - shown.length
  return `${shown.join('、')}${rest > 0 ? ` 等 ${siteRows.value.length} 站` : ''}`
})

function toggleListing(value: 'listed' | 'unlisted') {
  listingFilter.value = listingFilter.value === value ? 'all' : value
}

function clearLocal() {
  search.value = ''
  listingFilter.value = 'all'
}

/** 列表里的”清除筛选”先清本页条件；本页没有条件时才交给父级清除目录筛选。 */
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
    <button
      type="button"
      class="-ml-1 inline-flex items-center gap-1.5 rounded px-1 py-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
      :aria-label="returnToSite ? '返回站点' : '返回模型目录'"
      @click="emit('back')"
    >
      <ArrowLeft class="size-3.5" aria-hidden="true" />
      {{ returnToSite ? '返回站点' : '渠道与分组' }}
    </button>

    <!-- 首屏层级对齐 Demo 的模型页：返回入口之后就是页面级 H1（模型名）。
         稳定 key 与全部口径收进标题旁的 HelpTip，首屏不再重复解释段落，也不默认展示 key。 -->
    <div class="mt-4 flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1.5">
      <h1 class="text-[26px] font-semibold tracking-[-0.025em] sm:text-[30px]">{{ modelName }}</h1>
      <HelpTip label="模型详情口径">
        <div class="space-y-1.5">
          <p>
            模型稳定 key：<code class="font-mono break-all text-foreground" data-testid="model-detail-key">{{ modelKey }}</code>
          </p>
          <p>
            覆盖按站点 ID 与分组 ID 去重统计：同一站点的同一分组有多条报价记录时只算一个分组，接口返回的记录条数不会被当成分组数；分页时只代表当前页。
          </p>
          <p>
            按站点与分组展开，同一分组保留原站返回的每条报价记录。有效折算倍率是唯一主值，旁边给出原站标称倍率与计价单位；缺少可比倍率时显示「—」，不补 0，也不参与最低价比较。官方参考价、上下文长度与来源类型不在当前接口返回内，因此不展示。
          </p>
          <p>
            点分组名打开所在站点详情；「加入试测」沿用服务端资格检查，只有可入队的记录会创建任务。
          </p>
        </div>
      </HelpTip>
    </div>

    <div
      v-if="state.phase === 'ready' && items.length > 0"
      data-testid="model-detail-overview"
      class="grid gap-x-8 gap-y-4 border-y py-3.5 sm:grid-cols-3"
    >
      <div>
        <div class="text-[11px] text-muted-foreground">覆盖</div>
        <p class="mt-1 text-sm">{{ coverageScope }}{{ siteCount }} 个站点 · {{ groupCount }} 个分组</p>
      </div>

      <div>
        <div class="text-[11px] text-muted-foreground">上架{{ scopeSuffix }}</div>
        <p class="mt-1 text-sm">已上架 {{ listedCount }}</p>
        <p class="text-[11px] text-muted-foreground">未上架 {{ items.length - listedCount }}</p>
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
          aria-label="在本模型分组中搜索"
          placeholder="搜索站点、分组或标签"
          class="max-w-xs"
          autocomplete="off"
        />
        <span class="text-[11px] text-muted-foreground">已显示 {{ visibleItems.length }} / {{ items.length }} 条</span>
        <Button v-if="localActive" variant="ghost" size="sm" @click="clearLocal">清除本页筛选</Button>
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
          aria-label="只看已上架记录"
          @click="toggleListing('listed')"
        >
          已上架 <span class="tabular-nums text-muted-foreground">{{ listedCount }}</span>
        </button>
        <button
          type="button"
          :class="chipClass"
          :aria-pressed="listingFilter === 'unlisted'"
          aria-label="只看未上架记录"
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
      @open-quality="emit('open-quality', $event)"
      @clear-filters="onClearFilters"
      @retry="emit('retry')"
    />
  </div>
</template>
