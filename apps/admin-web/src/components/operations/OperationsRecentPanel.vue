<script setup lang="ts">
import { CircleSlash, Sparkles } from '@lucide/vue'
import type { PublicationItem, RecentListing } from '@/api/operations'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'

// 最近上新：只显示服务端验真账本里已验真的分组发布记录。
// - available：分别展示三种分类（首次发布、已验真发布、重新上架），当前可用分开标记；
//   截断、空列表与缺证明计数如实展示，不声称为完整的全局上新列表。
// - unavailable：没有已授权来源，不展示条目、日期或数量。
// - invalid：有效载荷未通过约束校验，整体丢弃，不展示其中任何内容。
// - unsupported：未识别形态，只标记。
// 下架的历史证明（currently_available=false）仍然展示，但明确标注不代表当前可调用。
// 当前模型只是目录筛选器，不是"这次发布了这个模型"的证据。

defineProps<{ recent: RecentListing }>()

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
</script>

<template>
  <section
    class="min-w-0 space-y-3 rounded-lg border bg-card p-4"
    aria-labelledby="ops-recent-heading"
    data-testid="ops-recent"
  >
    <h3 id="ops-recent-heading" class="flex items-center gap-2 text-sm font-semibold">
      <Sparkles class="size-4" aria-hidden="true" />
      最近上新
    </h3>

    <!-- available: verified publication ledger -->
    <template v-if="recent.state === 'available'">
      <p class="text-xs leading-relaxed break-all text-muted-foreground" data-testid="ops-recent-identity">
        用途 {{ recent.category_key }} · 模型 {{ recent.model_key }} ·
        窗口 {{ fmt(recent.window_start) }} 至 {{ fmt(recent.window_end) }} ·
        历史覆盖 {{ recent.historic_coverage }}
      </p>

      <p class="text-xs text-muted-foreground" data-testid="ops-recent-coverage">
        检查范围：已扫描 {{ recent.scanned }} 个分组，{{ recent.authorized_sources }} 个有已授权来源，
        {{ recent.without_window_proof }} 个在窗口内没有证明。
        这是有界选择，不是全局上新列表，也不代表历史上从未发布。
      </p>

      <Alert v-if="recent.truncated" variant="warning" data-state="truncated">
        <CircleSlash class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>范围或输出已截断，这里不是完整的近期发布列表。</AlertDescription>
      </Alert>

      <div
        v-if="recent.items.length === 0"
        class="rounded-md border border-dashed p-3 text-sm text-muted-foreground"
        data-state="no-items"
      >
        窗口内没有已验真的发布记录。这不代表历史上从未发布；窗口外或未授权来源的记录不会出现在这里。
      </div>

      <ul v-else class="divide-y overflow-hidden rounded-lg border" aria-label="已验真发布记录" data-testid="ops-recent-items">
        <li
          v-for="item in recent.items"
          :key="item.event_id"
          class="min-w-0 bg-card px-4 py-3 text-sm"
          :data-classification="item.classification"
          :data-available="item.currently_available ? 'true' : 'false'"
        >
          <div class="flex flex-wrap items-center gap-2">
            <span class="font-medium">{{ item.site_id }} · {{ item.group_id }}</span>
            <Badge :variant="classVariant(item)" data-testid="ops-recent-classification">{{ classLabel(item) }}</Badge>
            <Badge v-if="!item.currently_available" variant="warning" data-testid="ops-recent-unavailable">已下架</Badge>
          </div>
          <p class="mt-1 text-xs text-muted-foreground">
            {{ fmt(item.occurred_at) }} · 来源 {{ item.source }} · 代数 {{ item.generation }}
            <template v-if="item.predecessor"> · 前驱 {{ item.predecessor }}</template>
          </p>
          <details class="mt-1">
            <summary class="cursor-pointer text-xs text-muted-foreground/70 hover:text-muted-foreground">
              证据引用 · 检查范围与限制
            </summary>
            <p class="mt-1 break-all text-xs text-muted-foreground">
              证据 {{ item.evidence_digest }}
            </p>
            <p class="text-xs text-muted-foreground">
              记录 {{ fmt(item.recorded_at) }}
            </p>
          </details>
        </li>
      </ul>

      <p class="text-xs leading-relaxed text-muted-foreground">
        "首次发布"须由验真端口确认发布者起源全程无缺口；"重新上架"须有先前下架记录；
        其他已验真转换为"已验真发布"。模型键是目录筛选条件，不是"这次发布了这个模型"的证据。
        下架后的记录仍可见，但<strong class="font-medium text-foreground">不代表可调用</strong>。
      </p>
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
