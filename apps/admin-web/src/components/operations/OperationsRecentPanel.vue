<script setup lang="ts">
import { computed, ref } from 'vue'
import { CircleSlash, Sparkles } from '@lucide/vue'
import type { PublicationItem, RecentListing } from '@/api/operations'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'

// 最近上新：只显示服务端验真账本里已验真的分组发布记录。
// - available：按分类筛选展示（首次发布、已验真发布、重新上架），当前可用分开标记；
//   截断、空列表与缺证明计数如实展示，不声称为完整的全局上新列表。
// - unavailable：没有已授权来源，不展示条目、日期或数量。
// - invalid：有效载荷未通过约束校验，整体丢弃，不展示其中任何内容。
// - unsupported：未识别形态，只标记。
// 下架的历史证明（currently_available=false）仍然展示，但明确标注不代表当前可调用。
// 当前模型只是目录筛选器，不是"这次发布了这个模型"的证据。

const props = defineProps<{ recent: RecentListing }>()

const CLASSIFICATION_LABEL: Record<string, string> = {
  first_publication: '首次发布',
  verified_publication: '已验真发布',
  relist: '重新上架',
}

const CLASSIFICATION_VARIANT: Record<string, 'neutral' | 'success' | 'warning'> = {
  first_publication: 'success',
  verified_publication: 'neutral',
  relist: 'warning',
}

const CLASSIFICATION_ORDER = ['first_publication', 'verified_publication', 'relist'] as const

function classLabel(item: PublicationItem): string {
  return CLASSIFICATION_LABEL[item.classification] ?? item.classification
}

function classVariant(item: PublicationItem): 'neutral' | 'success' | 'warning' {
  return CLASSIFICATION_VARIANT[item.classification] ?? 'neutral'
}

const dateFormatter = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'short' })

function fmt(value: string): string {
  const d = new Date(value)
  return Number.isNaN(d.getTime()) ? value : dateFormatter.format(d)
}

type ClassFilter = 'all' | PublicationItem['classification']
const filter = ref<ClassFilter>('all')

const available = computed(() =>
  props.recent.state === 'available' ? props.recent : null,
)
const items = computed(() => available.value?.items ?? [])
/** 模板里的 v-if 不会收窄联合类型，这里把可用分支的字段单独暴露。 */
const scanned = computed(() => available.value?.scanned ?? 0)
const authorizedSources = computed(() => available.value?.authorized_sources ?? 0)
const withoutProof = computed(() => available.value?.without_window_proof ?? 0)
const truncated = computed(() => available.value?.truncated ?? false)
const historicCoverage = computed(() => available.value?.historic_coverage ?? 'unknown')
const counts = computed(() => {
  const result: Record<string, number> = { all: items.value.length }
  for (const key of CLASSIFICATION_ORDER) result[key] = 0
  for (const item of items.value) result[item.classification] = (result[item.classification] ?? 0) + 1
  return result
})
const filtered = computed(() =>
  filter.value === 'all' ? items.value : items.value.filter((item) => item.classification === filter.value),
)
// 切换范围时上一轮的分类筛选可能把新数据全挡住；回到“全部”而不是显示空。
const options = computed(() => [
  { key: 'all' as const, label: '全部' },
  ...CLASSIFICATION_ORDER.map((key) => ({ key, label: CLASSIFICATION_LABEL[key]! })),
])
</script>

<template>
  <section
    class="min-w-0 space-y-2.5"
    aria-labelledby="ops-recent-heading"
    data-testid="ops-recent"
  >
    <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1.5">
      <h3 id="ops-recent-heading" class="flex items-center gap-2 text-sm font-semibold">
        <Sparkles class="size-4" aria-hidden="true" />
        最近上新
        <span class="text-[11px] font-normal text-muted-foreground">近 30 日已验真的分组发布</span>
      </h3>
      <div
        v-if="available"
        class="flex flex-wrap gap-1"
        role="group"
        aria-label="按发布分类筛选最近上新"
      >
        <button
          v-for="opt in options"
          :key="opt.key"
          type="button"
          class="rounded-[4px] border px-1.5 py-0.5 text-[10px] transition-colors"
          :class="
            filter === opt.key
              ? 'border-primary/30 bg-accent text-accent-foreground'
              : 'border-border bg-card text-muted-foreground hover:text-foreground'
          "
          :aria-pressed="filter === opt.key"
          @click="filter = opt.key"
        >
          {{ opt.label }} <span class="tabular-nums">{{ counts[opt.key] ?? 0 }}</span>
        </button>
      </div>
    </div>

    <!-- available: verified publication ledger -->
    <template v-if="available">
      <p class="text-[11px] text-muted-foreground" data-testid="ops-recent-coverage">
        扫描 {{ scanned }} 个分组 · {{ authorizedSources }} 个有已授权来源 ·
        {{ withoutProof }} 个在窗口内没有证明
      </p>

      <Alert v-if="truncated" variant="warning" data-state="truncated">
        <CircleSlash class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>范围或输出已截断，这里不是完整的近期发布列表。</AlertDescription>
      </Alert>

      <div
        v-if="items.length === 0"
        class="rounded-md border border-dashed p-3 text-sm text-muted-foreground"
        data-state="no-items"
      >
        窗口内没有已验真的发布记录。这不代表历史上从未发布；窗口外或未授权来源的记录不会出现在这里。
      </div>

      <div v-else class="overflow-hidden rounded-lg border bg-card">
        <div
          class="hidden grid-cols-[1.4fr_150px_120px_90px] gap-3 border-b bg-muted/40 px-4 py-1.5 text-[11px] text-muted-foreground lg:grid"
        >
          <span>站点 · 分组</span><span>发生时间</span><span>分类</span><span>当前</span>
        </div>
        <ul v-if="filtered.length > 0" class="divide-y" aria-label="已验真发布记录" data-testid="ops-recent-items">
          <li
            v-for="item in filtered"
            :key="item.event_id"
            class="grid gap-x-3 gap-y-1 px-4 py-2.5 text-[13px] lg:grid-cols-[1.4fr_150px_120px_90px] lg:items-center"
            :data-classification="item.classification"
            :data-available="item.currently_available ? 'true' : 'false'"
          >
            <div class="min-w-0">
              <p class="truncate font-medium">{{ item.site_id }} · {{ item.group_id }}</p>
              <p class="text-[11px] text-muted-foreground">
                来源 {{ item.source }} · 代数 {{ item.generation }}
                <template v-if="item.predecessor"> · 前驱 {{ item.predecessor }}</template>
              </p>
            </div>
            <div class="text-[11px] text-muted-foreground lg:text-[12px]">{{ fmt(item.occurred_at) }}</div>
            <div>
              <Badge :variant="classVariant(item)" data-testid="ops-recent-classification">{{ classLabel(item) }}</Badge>
            </div>
            <div>
              <Badge v-if="!item.currently_available" variant="warning" data-testid="ops-recent-unavailable">已下架</Badge>
              <span v-else class="text-[11px] text-muted-foreground">可调用</span>
            </div>
            <details class="lg:col-span-4">
              <summary class="cursor-pointer text-[10px] text-muted-foreground/70 hover:text-muted-foreground">
                证据与记录
              </summary>
              <p class="mt-1 text-[10px] break-all text-muted-foreground">
                证据 {{ item.evidence_digest }} · 记录 {{ fmt(item.recorded_at) }}
              </p>
            </details>
          </li>
        </ul>
        <p v-else class="px-4 py-5 text-sm text-muted-foreground" data-state="filtered-empty">
          该分类下暂无发布记录。切换到「全部」查看其余分类。
        </p>
      </div>

      <details class="rounded-md border border-dashed px-3 py-2">
        <summary class="cursor-pointer text-[11px] text-muted-foreground hover:text-foreground">
          分类口径与本页边界
        </summary>
        <p class="mt-1 text-[11px] leading-5 text-muted-foreground">
          "首次发布"须由验真端口确认发布者起源全程无缺口；"重新上架"须有先前下架记录；其他已验真转换为"已验真发布"。
          模型键是目录筛选条件，不是"这次发布了这个模型"的证据。下架后的记录仍可见，但不代表可调用。
          历史覆盖 {{ historicCoverage }}；这是有界选择，不是全局上新列表，也不代表历史上从未发布。
        </p>
      </details>
    </template>

    <!-- unavailable: no authorized source yet -->
    <Alert v-else-if="recent.state === 'unavailable'" data-state="unavailable">
      <CircleSlash class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertDescription>
          暂不可用：服务端还没有可验证的来源，历史覆盖未知。
          这里不显示列表、日期或数量，也不代表最近没有上新。
        </AlertDescription>
        <p class="text-xs break-all text-muted-foreground">
          原因 {{ recent.reason }} · 来源 {{ recent.provenance }} · 历史覆盖 {{ recent.historic_coverage }}
        </p>
      </div>
    </Alert>

    <!-- invalid: parser rejected the available payload -->
    <Alert v-else-if="recent.state === 'invalid'" variant="warning" data-state="invalid">
      <CircleSlash class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <AlertDescription>
        服务端返回的发布记录未通过范围或格式校验，已整体丢弃，没有显示任何内容。
        请确认管理端与后端版本匹配。
      </AlertDescription>
    </Alert>

    <!-- unsupported: unrecognized shape -->
    <Alert v-else variant="warning" data-state="unsupported">
      <CircleSlash class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <AlertDescription>
        服务端返回了管理端无法识别的最近上新形态，已按"未知"处理，没有显示任何内容。
      </AlertDescription>
    </Alert>
  </section>
</template>
