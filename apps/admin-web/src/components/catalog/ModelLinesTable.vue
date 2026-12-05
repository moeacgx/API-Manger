<script setup lang="ts">
import { computed } from 'vue'
import {
  ArrowLeft,
  ChevronRight,
  Filter,
  FlaskConical,
  LoaderCircle,
  PackageCheck,
  PackageX,
  TriangleAlert,
} from '@lucide/vue'
import type { LineItem, TagItem } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import type { ListState } from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import {
  formatTimestamp,
  lineRowKey,
  listingStatus,
  quotePrimary,
  quoteStatus,
  rankLines,
} from '@/lib/catalog-format'
import { compareDecimal, parsePositiveDecimal, type PositiveDecimal } from '@/lib/decimal-multiplier'
import QuoteDisplay from './QuoteDisplay.vue'
import StatusBadge from './StatusBadge.vue'

// 模型优先：默认按模型汇总这一页线路（模型 → 站点/分组 → 线路）。
// 点模型后由父组件把 model_key 作为服务端筛选，再按站点 → 分组展开线路；
// 倍率仍是唯一主值，缺项不补 0，也不参与最低价比较。

const props = withDefaults(
  defineProps<{
    state: ListState<LineItem>
    tags: TagItem[]
    hasFilters: boolean
    busy?: boolean
    /** 当前是否只看某个模型；非空时进入“站点 → 分组 → 线路”视图。 */
    modelKey?: string | null
  }>(),
  { modelKey: null },
)

const emit = defineEmits<{
  'open-site': [id: string]
  'focus-model': [key: string]
  'clear-model': []
  /** 手动加入试测：把整条线路交给入库页的资格检查入口。 */
  'manual-intake': [line: LineItem]
  'clear-filters': []
  retry: []
}>()

const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))

function tagLabel(key: string): string {
  return tagNames.value.get(key) ?? key
}

function visibleTags(keys: readonly string[]): { shown: string[]; rest: number } {
  return { shown: keys.slice(0, 2), rest: Math.max(0, keys.length - 2) }
}

function errorCopy() {
  return describeCatalogError(props.state.error)
}

interface ModelRow {
  key: string
  name: string
  lines: LineItem[]
  sites: string[]
  groups: number
  listed: number
  total: number
  min: { line: LineItem; value: PositiveDecimal } | null
  unverified: number
  categories: string[]
  tagKeys: string[]
}

/** 只用于展示排序：可比且有界正十进制的倍率，其余保持原相对顺序排在后面。 */
function modelRows(items: readonly LineItem[]): ModelRow[] {
  const byKey = new Map<string, LineItem[]>()
  for (const line of items) {
    const list = byKey.get(line.model_key)
    if (list) list.push(line)
    else byKey.set(line.model_key, [line])
  }
  const rows: ModelRow[] = []
  for (const [key, lines] of byKey) {
    let min: ModelRow['min'] = null
    for (const line of lines) {
      const value =
        line.quote.state === 'comparable' && line.quote.effective_multiplier
          ? parsePositiveDecimal(line.quote.effective_multiplier)
          : null
      if (value && (!min || compareDecimal(value, min.value) < 0)) min = { line, value }
    }
    rows.push({
      key,
      name: lines[0]!.model_name,
      lines,
      sites: [...new Set(lines.map((line) => line.site_name))],
      groups: new Set(lines.map((line) => `${line.site_id}\u0000${line.group_id}`)).size,
      listed: lines.filter((line) => line.listed).length,
      total: lines.length,
      min,
      unverified: lines.filter((line) => line.quote.state !== 'comparable').length,
      categories: [...new Set(lines.map((line) => line.category_key).filter(Boolean))],
      tagKeys: [...new Set(lines.flatMap((line) => line.confirmed_tag_keys))],
    })
  }
  // 有可比报价的模型按最低倍率升序；无可比报价的保持首次出现顺序。
  const withMin = rows.filter((row): row is ModelRow & { min: NonNullable<ModelRow['min']> } => row.min !== null)
  const without = rows.filter((row) => row.min === null)
  withMin.sort((a, b) => compareDecimal(a.min.value, b.min.value))
  return [...withMin, ...without]
}

const models = computed(() => modelRows(props.state.items))

interface GroupBlock {
  key: string
  siteId: string
  siteName: string
  groupName: string
  category: string | null
  lines: LineItem[]
  listed: number
  min: string | null
}

/** 单模型视图：站点 → 分组；组内线路保持倍率排序。 */
const groups = computed<GroupBlock[]>(() => {
  const blocks = new Map<string, GroupBlock>()
  for (const line of rankLines(props.state.items)) {
    const key = `${line.site_id}\u0000${line.group_id}`
    let block = blocks.get(key)
    if (!block) {
      block = {
        key,
        siteId: line.site_id,
        siteName: line.site_name,
        groupName: line.group_name,
        category: line.category_key || null,
        lines: [],
        listed: 0,
        min: null,
      }
      blocks.set(key, block)
    }
    block.lines.push(line)
    if (line.listed) block.listed += 1
    if (block.min === null && line.quote.state === 'comparable') {
      block.min = quotePrimary(line.quote).value
    }
  }
  return [...blocks.values()]
})

const focusedName = computed(() => props.state.items[0]?.model_name ?? props.modelKey ?? '')
</script>

<template>
  <div :aria-busy="state.phase === 'loading'" class="space-y-4">
    <p v-if="state.phase === 'idle'" class="rounded-lg border bg-card p-4 text-sm">
      尚未读取：这里显示同源后端返回的模型线路。
    </p>

    <div
      v-else-if="state.phase === 'loading'"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-4 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在载入模型线路…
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
      <p class="font-medium text-foreground">没有符合条件的模型线路</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        {{ hasFilters ? '当前搜索或筛选没有命中记录。' : '目录里还没有模型线路；先收录站点后才会出现。' }}
      </p>
      <Button v-if="hasFilters" variant="outline" class="mt-4" @click="emit('clear-filters')">
        清除筛选
      </Button>
    </div>

    <!-- 模型视图：一行一个模型；点开后才看它的站点、分组与线路。 -->
    <template v-else-if="modelKey === null">
      <div class="overflow-hidden rounded-lg border bg-card">
        <table class="w-full border-collapse text-sm" data-testid="model-lines-table">
          <caption class="sr-only">
            按模型汇总当前页线路：站点与分组数、已上架线路、最低折算倍率；待核对或不可比报价不参与最低价。
          </caption>
          <thead>
            <tr class="border-b bg-muted/50 text-left text-[11px] text-muted-foreground">
              <th scope="col" class="px-4 py-2 font-medium">模型</th>
              <th scope="col" class="px-4 py-2 font-medium">站点 · 分组</th>
              <th scope="col" class="px-4 py-2 text-right font-medium">线路</th>
              <th scope="col" class="px-4 py-2 text-right font-medium">最低折算倍率</th>
              <th scope="col" class="px-4 py-2 font-medium">用途 · 标签</th>
              <th scope="col" class="px-4 py-2 text-right font-medium"><span class="sr-only">操作</span></th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in models" :key="row.key" class="border-b align-top last:border-b-0">
              <td class="px-4 py-2.5">
                <div class="flex items-start gap-2">
                  <div class="min-w-0">
                    <p class="font-medium text-foreground">{{ row.name }}</p>
                    <p class="font-mono text-[11px] break-all text-muted-foreground">{{ row.key }}</p>
                  </div>
                  <button
                    type="button"
                    class="mt-0.5 grid size-8 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-accent-foreground"
                    :aria-label="`只看模型 ${row.name} 的全部线路`"
                    :title="`只看 ${row.name} 的全部线路`"
                    @click="emit('focus-model', row.key)"
                  >
                    <Filter class="size-4" aria-hidden="true" />
                  </button>
                </div>
              </td>
              <td class="px-4 py-2.5">
                <button
                  type="button"
                  class="text-left text-[13px] font-medium text-foreground underline-offset-4 hover:underline"
                  @click="emit('open-site', row.lines[0]!.site_id)"
                >
                  {{ row.sites.slice(0, 2).join('、') }}<span v-if="row.sites.length > 2" class="text-muted-foreground"> 等 {{ row.sites.length }} 站</span>
                </button>
                <p class="text-[11px] text-muted-foreground">{{ row.groups }} 个分组</p>
              </td>
              <td class="px-4 py-2.5 text-right">
                <p class="tabular-nums text-[13px]">{{ row.total }} 条</p>
                <p class="text-[11px] text-muted-foreground">已上架 {{ row.listed }}</p>
              </td>
              <td class="px-4 py-2.5 text-right">
                <template v-if="row.min">
                  <p class="tabular-nums text-[13px] font-semibold">
                    {{ quotePrimary(row.min.line.quote).value }}
                  </p>
                  <p class="text-[11px] text-muted-foreground">{{ row.min.line.site_name }} · {{ row.min.line.group_name }}</p>
                </template>
                <p v-else class="text-[11px] text-muted-foreground">暂无可比报价</p>
                <p v-if="row.unverified > 0" class="text-[10px] text-warning">报价待核对 · {{ row.unverified }} 条</p>
              </td>
              <td class="px-4 py-2.5">
                <div class="flex flex-wrap gap-1">
                  <code v-for="key in row.categories" :key="key" class="rounded border border-border bg-muted px-1.5 py-0.5 text-[11px]">{{ key }}</code>
                  <span v-if="row.categories.length === 0" class="text-[11px] text-muted-foreground">待判断</span>
                </div>
                <div class="mt-1 flex flex-wrap gap-1">
                  <span
                    v-for="key in visibleTags(row.tagKeys).shown"
                    :key="key"
                    class="rounded border border-border bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground"
                  >
                    {{ tagLabel(key) }}
                  </span>
                  <span v-if="visibleTags(row.tagKeys).rest > 0" class="text-[10px] text-muted-foreground">
                    +{{ visibleTags(row.tagKeys).rest }}
                  </span>
                </div>
              </td>
              <td class="px-4 py-2.5 text-right">
                <Button
                  variant="ghost"
                  size="sm"
                  class="whitespace-nowrap"
                  :aria-label="`打开 ${row.name} 的线路比较`"
                  @click="emit('focus-model', row.key)"
                >
                  看线路
                  <ChevronRight aria-hidden="true" />
                </Button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center gap-1 text-[11px] leading-5 text-muted-foreground/80">
        <span>模型汇总</span>
        <HelpTip label="模型汇总口径">
          这里按当前筛选结果的模型汇总；点模型后按站点与分组展开线路。倍率为折算后的服务端原值，缺项不补 0。
        </HelpTip>
      </div>
    </template>

    <!-- 单模型视图：返回全部模型 → 站点 → 分组 → 线路。 -->
    <template v-else>
      <div class="flex flex-wrap items-baseline justify-between gap-2">
        <button
          type="button"
          class="-ml-1 inline-flex items-center gap-1.5 rounded px-1 py-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
          @click="emit('clear-model')"
        >
          <ArrowLeft class="size-3.5" aria-hidden="true" />
          全部模型
        </button>
        <p class="text-[11px] text-muted-foreground">
          {{ focusedName }} · {{ groups.length }} 个分组 · {{ state.items.length }} 条线路
        </p>
      </div>

      <div v-for="group in groups" :key="group.key" class="overflow-hidden rounded-lg border bg-card">
        <div class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-b bg-muted/40 px-4 py-2">
          <div class="min-w-0">
            <p class="text-[13px] font-medium">
              {{ group.siteName }} · {{ group.groupName }}
            </p>
            <p class="mt-0.5 flex flex-wrap items-center gap-1 text-[10px] text-muted-foreground">
              <code v-if="group.category" class="rounded border border-border bg-card px-1 py-0.5">{{ group.category }}</code>
              <span v-else class="rounded border border-dashed px-1 py-0.5">待判断</span>
              <span>已上架 {{ group.listed }}/{{ group.lines.length }} 条</span>
              <span v-if="group.min" class="tabular-nums">最低 {{ group.min }}</span>
            </p>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <Button variant="ghost" size="sm" @click="emit('open-site', group.siteId)">打开站点</Button>
          </div>
        </div>

        <div class="hidden grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_110px_90px] gap-3 border-b px-4 py-1.5 text-[11px] text-muted-foreground lg:grid">
          <span>线路</span><span>折算倍率</span><span>状态</span><span class="text-right">试测</span>
        </div>
        <ul class="divide-y">
          <li
            v-for="line in group.lines"
            :key="lineRowKey(line)"
            class="grid gap-x-3 gap-y-1.5 px-4 py-2.5 lg:grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_110px_90px] lg:items-center"
          >
            <div class="min-w-0">
              <p class="truncate text-[13px] font-medium">{{ line.model_name }}</p>
              <p class="font-mono text-[10px] break-all text-muted-foreground">{{ line.id }}</p>
              <div class="mt-0.5 flex flex-wrap gap-1">
                <span
                  v-for="key in visibleTags(line.confirmed_tag_keys).shown"
                  :key="key"
                  class="rounded border border-border bg-muted px-1 py-0.5 text-[10px] text-muted-foreground"
                >
                  {{ tagLabel(key) }}
                </span>
                <span v-if="visibleTags(line.confirmed_tag_keys).rest > 0" class="text-[10px] text-muted-foreground">
                  +{{ visibleTags(line.confirmed_tag_keys).rest }}
                </span>
                <span v-if="line.confirmed_tag_keys.length === 0" class="text-[10px] text-muted-foreground">未确认标签</span>
              </div>
            </div>
            <div>
              <QuoteDisplay :quote="line.quote" compact />
            </div>
            <div class="flex flex-wrap items-center gap-1.5">
              <StatusBadge :tone="listingStatus(line.listed).tone" :icon="line.listed ? PackageCheck : PackageX">
                {{ listingStatus(line.listed).text }}
              </StatusBadge>
              <StatusBadge :tone="quoteStatus(line.quote.state).tone">
                {{ quoteStatus(line.quote.state).text }}
              </StatusBadge>
              <span class="text-[10px] text-muted-foreground">{{ formatTimestamp(line.quote.checked_at) }}</span>
            </div>
            <div class="lg:text-right">
              <!-- 手动入口与规则试测走同一个后端资格检查；这里不推算资格。 -->
              <button
                type="button"
                class="inline-flex min-h-9 items-center gap-1.5 rounded-md px-2 text-sm font-medium text-foreground hover:bg-accent hover:text-accent-foreground"
                :aria-label="`把 ${line.model_name} 手动加入试测`"
                @click="emit('manual-intake', line)"
              >
                <FlaskConical class="size-4" aria-hidden="true" />
                加入试测
              </button>
            </div>
          </li>
        </ul>
      </div>
    </template>
  </div>
</template>
