<script setup lang="ts">
import { computed } from 'vue'
import { Banknote, Info, TriangleAlert } from '@lucide/vue'
import type { DemoCost, SavedSiteGroups } from '@/api/operations'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { formatInstant, formatMultiplier } from './format'

// 常用分组成本：以原 Demo 的单张分组卡为单位，桌面三列、窄屏自然堆叠。
// - 正式数据只用 saved_site_groups.group_quotes（可选加法投影）；没有该字段的旧后端
//   退回可信的单条 minimum_comparable，绝不用 fixture 或推断补出正式未知。
// - 卡片分别显示“最低可比倍率”（目录报价）与独立的“实际综合倍率”：
//   没有账单证据时实际倍率保持“待核对”，不补 0、不把目录报价冒充实付。
// - 只有本机回环演示的 demo_home.costs 会替换卡片展示，并明确标注“演示数据”。

const props = defineProps<{ saved: SavedSiteGroups; demoCosts?: DemoCost[] }>()
const emit = defineEmits<{ openFinance: [] }>()

const minimum = computed(() => props.saved.minimum_comparable)
const demo = computed(() => props.demoCosts ?? [])
const groupQuotes = computed(() => props.saved.group_quotes ?? null)

interface CostCard {
  key: string
  site: string
  group: string
  model: string
  quote: string | null
  actual: string | null
  actualNote: string
  coverage: string | null
  demo: boolean
}

/** 演示投影优先；否则用正式组级投影。两者都没有时保持单条报价的旧路径。 */
const cards = computed<CostCard[]>(() => {
  if (demo.value.length > 0) {
    return demo.value.map((item) => ({
      key: `${item.site_id}\u0000${item.group_id}`,
      site: item.site_name,
      group: item.group_name,
      model: item.model_name,
      quote: item.quote_multiplier,
      actual: item.actual_multiplier,
      actualNote: item.actual_reason ?? '已有对账证据',
      coverage: item.coverage,
      demo: true,
    }))
  }
  if (groupQuotes.value === null) return []
  return groupQuotes.value.items.map((item) => ({
    key: `${item.site_id}\u0000${item.group_id}`,
    site: item.site_name,
    group: item.group_name,
    model: item.model_name,
    quote: item.minimum_comparable?.effective_multiplier ?? null,
    actual: null,
    actualNote: '待核对 · 未接入账单证据',
    coverage: item.minimum_comparable ? `核对 ${formatInstant(item.minimum_comparable.checked_at)}` : null,
    demo: false,
  }))
})
const showsCards = computed(() => demo.value.length > 0 || groupQuotes.value !== null)
</script>

<template>
  <section class="min-w-0 space-y-3" aria-labelledby="ops-price-heading" data-testid="ops-price">
    <div class="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
      <h3 id="ops-price-heading" class="flex items-center gap-2 text-sm font-semibold">
        <Banknote class="size-4" aria-hidden="true" />
        常用分组成本
        <HelpTip label="报价口径与覆盖">
          <p class="tabular-nums" data-testid="ops-price-coverage">
            已检查 {{ saved.scanned }} 条线路：{{ saved.comparable }} 条可比，{{ saved.excluded }} 条已排除。
          </p>
          <p class="mt-1.5">
            已排除的线路资料未知、过期、未上架、未授权或不可比，它们可能存在更低的价格，这里不声称没有。
            卡片里的“最低可比倍率”是目录报价，不是财务实付、覆盖、成本或毛利；完整核对在“财务核对”页，那里不会补零或猜测。
          </p>
          <p class="mt-1.5">
            只有已对账的账单证据才能给出“实际综合倍率”；未接入证据时保持“待核对”。没有可比报价的组不补 0。
          </p>
        </HelpTip>
      </h3>
      <p class="text-[11px] text-muted-foreground" data-testid="ops-price-identity">
        用途 {{ saved.category_key }} · 模型 {{ saved.model_key }} · {{ saved.currency }} · {{ saved.billing_unit }} ·
        {{ formatInstant(saved.as_of) }}
      </p>
    </div>

    <!-- 卡片路径：本机演示投影或正式组级投影 -->
    <template v-if="showsCards">
      <p v-if="demo.length > 0" class="flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground" data-testid="ops-price-demo">
        <Badge variant="warning">演示数据</Badge>
        本机合成，不连接真实上游或账单；正式报价与审批资格不变。
      </p>
      <p v-else-if="groupQuotes?.truncated" class="flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground" data-state="cards-truncated">
        <TriangleAlert class="size-3.5 shrink-0" aria-hidden="true" />
        收藏站点下的组超过上限，这里按站点与组稳定顺序列出前 {{ groupQuotes.items.length }} 个；各组最低价仍来自同一完整扫描。
      </p>

      <div v-if="cards.length > 0" class="grid gap-3 lg:grid-cols-3" data-testid="ops-cost-cards">
        <article
          v-for="card in cards"
          :key="card.key"
          class="min-w-0 rounded-lg border bg-card p-4"
          :data-demo="card.demo ? 'true' : 'false'"
        >
          <div class="min-w-0">
            <p class="truncate text-[13px] font-medium">{{ card.site }} · {{ card.group }}</p>
            <p class="truncate text-[11px] text-muted-foreground">代表模型 {{ card.model }}</p>
          </div>

          <dl class="mt-3 space-y-2.5 text-xs">
            <div>
              <dt class="flex items-center gap-1 text-[11px] text-muted-foreground">
                最低可比倍率
              </dt>
              <dd v-if="card.quote !== null" class="mt-0.5 flex flex-wrap items-baseline gap-2">
                <span class="text-lg font-semibold tabular-nums">{{ formatMultiplier(card.quote) }}</span>
                <Badge variant="neutral">目录报价</Badge>
              </dd>
              <dd v-else class="mt-0.5 text-muted-foreground">暂无可比报价</dd>
            </div>

            <div>
              <dt class="flex items-center gap-1 text-[11px] text-muted-foreground">
                实际综合倍率
              </dt>
              <dd v-if="card.actual !== null" class="mt-0.5">
                <span class="text-lg font-semibold tabular-nums">{{ formatMultiplier(card.actual) }}</span>
              </dd>
              <dd v-else class="mt-0.5 text-muted-foreground">{{ card.actualNote }}</dd>
              <dd v-if="card.coverage" class="text-[10px] text-muted-foreground">{{ card.coverage }}</dd>
            </div>
          </dl>
        </article>
      </div>
      <p v-else class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-state="no-groups">
        收藏站点下没有符合条件的已上架分组；这不等于没有更低价格。
      </p>

      <div class="flex justify-end">
        <Button variant="outline" size="sm" data-testid="ops-open-finance" @click="emit('openFinance')">
          前往“财务核对”
        </Button>
      </div>
    </template>

    <!-- 旧后端路径：没有 group_quotes，只给可信的单条报价，不制造卡片或假数据 -->
    <template v-else>
      <div v-if="minimum" class="flex flex-wrap items-end gap-x-4 gap-y-1 rounded-lg border bg-card p-4" data-state="minimum">
        <div class="min-w-0">
          <p class="text-[10px] text-muted-foreground">收藏站点内的最低可比倍率</p>
          <p class="mt-0.5 flex items-baseline gap-2">
            <span class="text-2xl font-semibold tabular-nums">{{ formatMultiplier(minimum.effective_multiplier) }}</span>
            <Badge variant="neutral">目录报价</Badge>
          </p>
        </div>
        <p class="min-w-0 flex-1 basis-full text-[11px] leading-5 break-all text-muted-foreground sm:basis-auto">
          {{ minimum.site_id }} · {{ minimum.group_id }}
          <span class="block text-muted-foreground/80">
            线路 {{ minimum.line_id }} · 报价 {{ minimum.quote_id }} · 核对 {{ formatInstant(minimum.checked_at) }}
          </span>
        </p>
        <Button variant="outline" size="sm" data-testid="ops-open-finance" @click="emit('openFinance')">
          前往“财务核对”
        </Button>
      </div>

      <div v-else class="rounded-lg border bg-card p-4">
        <Alert v-if="saved.truncated" variant="warning" data-state="truncated">
          <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <AlertDescription>
            匹配的线路超过 200 条上限，只检查了前 {{ saved.scanned }} 条，所以不给出最低倍率；
            前 {{ saved.scanned }} 条里的最低值不能代表全部收藏范围。
          </AlertDescription>
        </Alert>

        <Alert v-else data-state="none">
          <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <AlertDescription>
            <template v-if="saved.scanned === 0">
              这个范围内没有收藏站点下的匹配线路（没有收藏，或收藏站点下没有该用途与模型）。
            </template>
            <template v-else>
              检查了 {{ saved.scanned }} 条线路，没有符合条件的可比报价；这不等于价格为 0。
            </template>
          </AlertDescription>
        </Alert>

        <Button class="mt-3" variant="outline" size="sm" data-testid="ops-open-finance" @click="emit('openFinance')">
          前往“财务核对”
        </Button>
      </div>
    </template>
  </section>
</template>
