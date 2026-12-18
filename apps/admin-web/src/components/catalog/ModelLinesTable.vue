<script setup lang="ts">
import { useCatalogRuleLabel } from '@/lib/catalog-rule-labels'
import { computed } from 'vue'
import {
  ChevronRight,
  FlaskConical,
  LoaderCircle,
  PackageCheck,
  PackageX,
  TriangleAlert,
} from '@lucide/vue'
import type { LineItem, Quote, TagItem } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import type { ListState } from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import {
  formatNominal,
  formatPriceBasis,
  lineRowKey,
  listingStatus,
  quotePrimary,
  rankLines,
} from '@/lib/catalog-format'
import { compareDecimal, parsePositiveDecimal, type PositiveDecimal } from '@/lib/decimal-multiplier'
import StatusBadge from './StatusBadge.vue'

// 模型优先：默认按模型汇总这一页线路（模型 → 站点/分组 → 线路）。
// model_key 非空时由父级的模型详情页渲染：这里只负责“站点 → 分组 → 线路”列表，
// 返回入口、模型标题与概览都在详情页，避免同一层级出现两套标题。
// 倍率仍是唯一主值，缺项不补 0，也不参与最低价比较。

const ruleLabel = useCatalogRuleLabel()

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
  /** 打开模型详情页：由父级把 model_key 作为服务端筛选后整页展开。 */
  'open-model': [key: string]
  /** 手动加入试测：把整条线路交给入库页的资格检查入口。 */
  'manual-intake': [line: LineItem]
  'open-quality': [line: LineItem]
  'clear-filters': []
  retry: []
}>()

const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))

function tagLabel(key: string): string {
  return tagNames.value.get(key) ?? ruleLabel(key, '标签名称暂不可用')
}

function visibleTags(keys: readonly string[]): { shown: string[]; rest: number } {
  return { shown: keys.slice(0, 2), rest: Math.max(0, keys.length - 2) }
}

function errorCopy() {
  return describeCatalogError(props.state.error)
}

/**
 * 单模型分组的报价事实：有效折算倍率是主值，原站标称与计价单位只作参考。
 * 缺项保持缺项：主值没有时由模板显示「—」，不补 0，也不冒用其他口径。
 */
function quoteText(quote: Quote): { value: string | null; detail: string } {
  const nominal = formatNominal(quote)
  const basis = formatPriceBasis(quote)
  return {
    value: quotePrimary(quote).value,
    detail: [nominal ? `原站${nominal}` : null, basis].filter(Boolean).join(' · '),
  }
}

interface ModelRow {
  key: string
  name: string
  lines: LineItem[]
  sites: string[]
  groups: number
  min: { line: LineItem; value: PositiveDecimal } | null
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
      min,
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
      <p class="font-medium text-foreground">{{ modelKey === null ? '没有符合条件的模型线路' : '没有符合条件的分组' }}</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        {{ hasFilters ? '当前搜索或筛选没有命中记录。' : '目录里还没有模型线路。' }}
      </p>
      <Button v-if="hasFilters" variant="outline" class="mt-4" @click="emit('clear-filters')">
        清除筛选
      </Button>
    </div>

    <!-- 模型视图：一行一个模型；点开后才看它的站点、分组与记录。站点名单只是同模型的多站汇总，
         不是单站入口，因此保持纯文字，导航统一交给「看分组」。 -->
    <template v-else-if="modelKey === null">
      <div class="overflow-x-auto rounded-lg border bg-card">
        <table class="w-full border-collapse text-sm" data-testid="model-lines-table">
          <caption class="sr-only">
            按模型汇总当前页记录：含该模型的站点与分组、最低折算倍率；分组按站点 ID 与分组 ID 统计，无可比倍率时显示「—」。
          </caption>
          <thead>
            <tr class="border-b bg-muted/50 text-left text-[11px] text-muted-foreground">
              <th scope="col" class="px-2 py-2 font-medium sm:px-4">模型</th>
              <th scope="col" class="px-2 py-2 font-medium sm:px-4">站点 · 分组</th>
              <th scope="col" class="px-2 py-2 text-right font-medium sm:px-4">最低折算倍率</th>
              <th scope="col" class="hidden px-4 py-2 font-medium sm:table-cell">用途 · 标签</th>
              <th scope="col" class="px-2 py-2 text-right font-medium sm:px-4"><span class="sr-only">操作</span></th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in models" :key="row.key" class="border-b align-top last:border-b-0">
              <td class="px-2 py-2.5 sm:px-4">
                <div class="min-w-0">
                  <p class="break-words font-medium text-foreground">{{ row.name }}</p>
                  <p class="hidden font-mono text-[11px] break-all text-muted-foreground sm:block">{{ row.key }}</p>
                </div>
              </td>
              <td class="px-2 py-2.5 sm:px-4">
                <p class="break-words text-[13px] font-medium text-foreground">
                  {{ row.sites.slice(0, 2).join('、') }}<span v-if="row.sites.length > 2" class="text-muted-foreground"> 等 {{ row.sites.length }} 站</span>
                </p>
                <p class="text-[11px] text-muted-foreground">{{ row.groups }} 个分组</p>
              </td>
              <td class="px-2 py-2.5 text-right sm:px-4">
                <template v-if="row.min">
                  <p class="tabular-nums text-[13px] font-semibold">
                    {{ quotePrimary(row.min.line.quote).value }}
                  </p>
                  <p class="text-[11px] text-muted-foreground">{{ row.min.line.site_name }} · {{ row.min.line.group_name }}</p>
                </template>
                <p v-else class="flex items-center justify-end gap-1 text-[13px] text-muted-foreground">
                  —
                  <HelpTip label="倍率为何是「—」">
                    当前页这个模型的所有分组都没有可比的折算倍率：报价可能待核对、已过期或无可比计费口径。倍率缺项不补 0，也不参与最低价比较；可在模型详情里按分组查看原站标称倍率与折算口径。
                  </HelpTip>
                </p>
              </td>
              <td class="hidden px-4 py-2.5 sm:table-cell">
                <div class="flex flex-wrap gap-1">
                  <code v-for="key in row.categories" :key="key" class="rounded border border-border bg-muted px-1.5 py-0.5 text-[11px]">{{ ruleLabel(key) }}</code>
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
              <td class="px-2 py-2.5 text-right sm:px-4">
                <Button
                  variant="ghost"
                  size="sm"
                  class="whitespace-nowrap"
                  :aria-label="`查看 ${row.name} 的分组`"
                  @click="emit('open-model', row.key)"
                >
                  看分组
                  <ChevronRight aria-hidden="true" />
                </Button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center gap-1 text-[11px] leading-5 text-muted-foreground/80">
        <span>模型汇总 · 当前页</span>
        <HelpTip label="模型汇总口径">
          这里按当前筛选与分页返回的线路按模型汇总：分组按站点 ID 与分组 ID 去重统计，只代表当前页覆盖，不是全局分组数；倍率为折算后的服务端原值，缺项显示「—」，不补 0，也不参与最低价比较。
        </HelpTip>
      </div>
    </template>

    <!-- 单模型视图：站点 → 分组 → 记录；标题与返回入口由模型详情页提供。 -->
    <template v-else>
      <div v-for="group in groups" :key="group.key" class="overflow-hidden rounded-lg border bg-card">
        <div class="border-b bg-muted/40 px-4 py-2">
          <div class="min-w-0">
            <!-- 组名就是入口：原生按钮，Tab 可达、回车/空格可触发；目标仍是该分组所在站点。 -->
            <button
              type="button"
              class="-mx-1 flex min-h-9 max-w-full items-center gap-1 rounded px-1 text-left text-[13px] font-medium text-foreground underline-offset-4 hover:underline focus-visible:outline-2 focus-visible:outline-offset-2"
              :aria-label="`查看 ${group.siteName} · ${group.groupName} 所在站点`"
              @click="emit('open-site', group.siteId)"
            >
              <span class="break-words">{{ group.siteName }} · {{ group.groupName }}</span>
              <ChevronRight class="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
            </button>
            <p class="mt-0.5 flex flex-wrap items-center gap-1 text-[10px] text-muted-foreground">
              <code v-if="group.category" class="rounded border border-border bg-card px-1 py-0.5">{{ ruleLabel(group.category) }}</code>
              <span v-else class="rounded border border-dashed px-1 py-0.5">待判断</span>
              <span>已上架 {{ group.listed }}/{{ group.lines.length }} 条</span>
              <span v-if="group.min" class="tabular-nums">最低 {{ group.min }}</span>
            </p>
          </div>
        </div>

        <div class="hidden grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_110px_90px] gap-3 border-b px-4 py-1.5 text-[11px] text-muted-foreground lg:grid">
          <span>分组内报价</span><span>折算倍率</span><span>上架</span><span class="text-right">试测</span>
        </div>
        <ul class="divide-y">
          <li
            v-for="line in group.lines"
            :key="lineRowKey(line)"
            class="grid gap-x-3 gap-y-1.5 px-4 py-2.5 lg:grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_110px_90px] lg:items-center"
          >
            <div class="min-w-0">
              <button
                type="button"
                class="block max-w-full truncate text-left text-[13px] font-medium underline-offset-4 hover:underline"
                :aria-label="`查看 ${line.model_name} 的站点详情`"
                @click="emit('open-site', line.site_id)"
              >
                {{ line.model_name }}
              </button>
              <button type="button" class="ml-2 inline-flex min-h-9 items-center gap-1 rounded-md px-2 text-xs font-medium text-primary hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring" :aria-label="`在模型测试中核对 ${line.model_name}`" @click="emit('open-quality', line)">
                <FlaskConical class="size-4" aria-hidden="true" />模型测试
              </button>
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
            <!-- 单模型视图只给价格事实：有效折算倍率 + 原站标称 + 计价单位。
                 不贴可比/待核对标签，也不显示报价核对时间；缺少可比倍率时保持「—」。 -->
            <div class="min-w-0">
              <p class="flex items-center gap-1.5 text-[13px] font-semibold tabular-nums text-foreground">
                <span>{{ quoteText(line.quote).value ?? '—' }}</span>
                <span class="sr-only">折算倍率</span>
                <HelpTip v-if="quoteText(line.quote).value === null" label="折算倍率为何是「—」">
                  这条报价没有可比的折算倍率（可能待核对、已过期或计费口径不同）。原站标称倍率与计价单位只作参考，不会补 0，也不参与最低价比较。
                </HelpTip>
              </p>
              <p v-if="quoteText(line.quote).detail" class="break-words text-[11px] leading-relaxed text-muted-foreground">
                {{ quoteText(line.quote).detail }}
              </p>
            </div>
            <div>
              <StatusBadge :tone="listingStatus(line.listed).tone" :icon="line.listed ? PackageCheck : PackageX">
                {{ listingStatus(line.listed).text }}
              </StatusBadge>
            </div>
            <div class="lg:text-right">
              <!-- 手动入口与规则试测走同一个后端资格检查；这里不推算资格。 -->
              <button
                type="button"
                class="inline-flex min-h-9 items-center gap-1.5 whitespace-nowrap rounded-md px-2 text-xs font-medium text-foreground hover:bg-accent hover:text-accent-foreground"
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
