<script setup lang="ts">
import { computed } from 'vue'
import { Banknote, Info, TriangleAlert } from '@lucide/vue'
import type { SavedSiteGroups } from '@/api/operations'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { formatInstant, formatMultiplier } from './format'

// 收藏站点下分组的当前可比最低目录倍率。
// 这是目录报价，不是财务实付、覆盖、成本或毛利；截断、没有可比报价时没有最低价，
// 已排除的未知资料单独计数，绝不声称它们没有更低价格。

const props = defineProps<{ saved: SavedSiteGroups }>()
const emit = defineEmits<{ openFinance: [] }>()

const minimum = computed(() => props.saved.minimum_comparable)
</script>

<template>
  <section class="min-w-0 space-y-3 rounded-lg border bg-card p-4" aria-labelledby="ops-price-heading" data-testid="ops-price">
    <h3 id="ops-price-heading" class="flex items-center gap-2 text-sm font-semibold">
      <Banknote class="size-4" aria-hidden="true" />
      常用分组成本
      <span class="text-xs font-normal text-muted-foreground">收藏站点内的最低可比目录倍率</span>
    </h3>

    <p class="text-xs leading-relaxed break-all text-muted-foreground" data-testid="ops-price-identity">
      用途 {{ saved.category_key }} · 模型 {{ saved.model_key }} · 币种 {{ saved.currency }} ·
      计费口径 {{ saved.billing_unit }} · 读取时点 {{ formatInstant(saved.as_of) }}
    </p>

    <div v-if="minimum" class="min-w-0 space-y-1 rounded-md border p-3" data-state="minimum">
      <p class="flex flex-wrap items-center gap-2">
        <span class="text-2xl font-semibold tabular-nums">{{ formatMultiplier(minimum.effective_multiplier) }}</span>
        <Badge variant="neutral">目录报价</Badge>
      </p>
      <p class="text-xs break-all text-muted-foreground">
        站点 {{ minimum.site_id }} · 分组 {{ minimum.group_id }} · 线路 {{ minimum.line_id }} ·
        报价 {{ minimum.quote_id }} · 核对时间 {{ formatInstant(minimum.checked_at) }}
      </p>
    </div>

    <Alert v-else-if="saved.truncated" variant="warning" data-state="truncated">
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

    <p class="text-sm" data-testid="ops-price-coverage">
      已检查 {{ saved.scanned }} 条线路：{{ saved.comparable }} 条可比，{{ saved.excluded }} 条已排除。
    </p>
    <p v-if="saved.excluded > 0" class="text-xs leading-relaxed text-muted-foreground">
      已排除的线路资料未知、过期、未上架、未授权或不可比，它们可能存在更低的价格，这里不声称没有。
    </p>
    <p class="text-xs leading-relaxed text-muted-foreground">
      这是目录报价，不是财务实付、覆盖、成本或毛利；完整的成本与盈利核对请使用“财务核对”页，那里不会补零或猜测。
    </p>

    <Button variant="outline" size="sm" data-testid="ops-open-finance" @click="emit('openFinance')">前往“财务核对”</Button>
  </section>
</template>
