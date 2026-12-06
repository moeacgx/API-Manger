<script setup lang="ts">
import { computed } from 'vue'
import { ExternalLink } from '@lucide/vue'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  cardMetricValue,
  type CardCheckSummary,
  type CardMetricKey,
  type ModelCard,
} from '@/lib/quality-card'
import { checkKindLabel, outcomeCopy, sourceCopy } from '@/lib/quality-format'
import type { CheckKind, Outcome } from '@/api/quality'
import QualityDrawingPreview from './QualityDrawingPreview.vue'

// 一张模型卡片 = 精确来源 + 线路 + 分组 + 请求模型 + 映射版本。
// 渠道/分组与模型是定位信息，固定可见；测项只显示该测项自己的已加载口径。
// 缺失显示“—”，0 保留为 0；版本混合不合并成一个数。

const props = defineProps<{
  card: ModelCard
  /** 所有卡片里出现的、已勾选的测项列（用于保持列一致）。 */
  checks: CheckKind[]
  metrics: CardMetricKey[]
  canEditChannel?: boolean
}>()

const emit = defineEmits<{
  'open-channel': [{ siteId: string; intent: 'groups' | 'edit' }]
}>()

const METRIC_LABELS: Record<CardMetricKey, string> = {
  requests: '请求数',
  last_seen: '最近记录',
}

const source = computed(() => sourceCopy(props.card.source))

function summaryOf(kind: CheckKind): CardCheckSummary | null {
  return props.card.checks.find((entry) => entry.kind === kind) ?? null
}

function isMixed(summary: CardCheckSummary): boolean {
  return summary.versionMixed || summary.bankMixed
}

function outcomeText(outcome: Outcome): string {
  // 服务端“未配置”在卡片上明确显示“未测”，不暗示通过或失败。
  return outcome === 'not_configured' ? '未测' : outcomeCopy(outcome).text
}

function shortId(value: string): string {
  return value.length > 18 ? `${value.slice(0, 10)}…${value.slice(-4)}` : value
}

function valueOf(kind: CheckKind, summary: CardCheckSummary): string {
  switch (kind) {
    case 'availability':
      return summary.rate ?? '—'
    case 'candy':
      return summary.candyCorrect !== null && summary.candyEvaluated !== null
        ? `${summary.candyCorrect} / ${summary.candyEvaluated}`
        : '—'
    case 'cache_stability':
      return summary.cacheUnknown ? '—' : `${summary.cacheHits} / ${summary.cacheFields}`
    case 'model_authenticity':
      return summary.rate ?? '—'
    case 'veridrop':
      return summary.veridropScore !== null ? String(summary.veridropScore) : '—'
    case 'image_generation':
      return summary.validRate ?? '—'
    case 'html_drawing':
      return summary.latestOutcome ? outcomeText(summary.latestOutcome) : '—'
  }
}

function hintOf(kind: CheckKind, summary: CardCheckSummary): string {
  switch (kind) {
    case 'availability':
      return summary.passed + summary.failed > 0
        ? `通过 ${summary.passed} / 完成 ${summary.passed + summary.failed}`
        : '没有已测证据'
    case 'candy':
      return summary.candyEvaluated !== null ? '答对 / 已评估样本' : '没有样本级证据'
    case 'cache_stability':
      return summary.cacheUnknown ? '缓存字段未知，不计为未命中' : '命中 / 有字段样本'
    case 'model_authenticity':
      return summary.attempted > 0
        ? `有效样本 ${summary.successful} / ${summary.attempted} · 非指纹排名`
        : summary.latestOutcome === 'insufficient_evidence'
          ? '证据不足'
          : '没有已测证据'
    case 'veridrop':
      return summary.veridropScore !== null && summary.veridropSampleId
        ? `最近样本 ${shortId(summary.veridropSampleId)} · 0–100 样本分数`
        : '没有 0–100 样本分数'
    case 'image_generation':
      return summary.attempted > 0
        ? `样本 ${summary.successful} / ${summary.attempted}`
        : '没有已测证据'
    case 'html_drawing':
      return '状态条只展示样本状态'
  }
}

function versionChips(summary: CardCheckSummary): string[] {
  const chips = summary.versions.map((entry) => `v${entry.version} × ${entry.rounds}`)
  if (summary.bankMixed) {
    chips.push(...summary.bankVersions.map((entry) => `题库 ${entry.version} × ${entry.rounds}`))
  }
  return chips
}

function openChannel(intent: 'groups' | 'edit') {
  const catalog = props.card.catalog
  if (!catalog) return
  emit('open-channel', { siteId: catalog.siteId, intent })
}
</script>

<template>
  <article
    class="min-w-0 rounded-lg border border-primary/25 bg-card"
    data-testid="model-card"
    :data-card-key="card.key"
  >
    <header class="flex flex-wrap items-start justify-between gap-x-3 gap-y-2 border-b px-3 py-2">
      <div class="min-w-0">
        <p class="text-sm font-semibold break-all">{{ card.requestModel }}</p>
        <p class="mt-0.5 text-[11px] text-muted-foreground" data-testid="card-location">
          <template v-if="card.catalog">
            {{ card.catalog.siteName }} · {{ card.catalog.groupName }}
            <span class="ml-1 font-mono break-all">{{ card.catalog.siteId }} / {{ card.catalog.groupId }}</span>
          </template>
          <template v-else>
            未关联渠道 · 已知分组键 <span class="font-mono break-all">{{ card.groupId }}</span>
          </template>
        </p>
        <p class="mt-0.5 font-mono text-[11px] break-all text-muted-foreground">
          线路 {{ card.lineId }} · 映射 {{ card.mappingVersion }} · 期望 {{ card.expectedModel }}
        </p>
      </div>
      <div class="flex flex-wrap items-center gap-1.5">
        <Badge :variant="source.tone" class="px-2 py-0 text-xs">
          <component :is="source.icon" aria-hidden="true" />
          {{ source.text }}
        </Badge>
        <Badge variant="neutral" class="px-2 py-0 text-xs tabular-nums">
          {{ card.rounds }} 轮已加载
        </Badge>
        <template v-if="card.catalog">
          <Button
            variant="ghost"
            size="sm"
            class="min-h-8 px-2 text-xs"
            data-testid="open-channel-groups"
            @click="openChannel('groups')"
          >
            查看渠道分组
          </Button>
          <Button
            v-if="canEditChannel"
            variant="ghost"
            size="sm"
            class="min-h-8 px-2 text-xs"
            data-testid="open-channel-edit"
            @click="openChannel('edit')"
          >
            编辑渠道
          </Button>
        </template>
        <span v-else class="flex items-center gap-1 text-[11px] text-muted-foreground">
          <ExternalLink class="size-3.5" aria-hidden="true" />
          渠道信息未关联
        </span>
      </div>
    </header>

    <div class="space-y-2 px-3 py-2">
      <dl v-if="metrics.length > 0" class="flex flex-wrap gap-x-4 gap-y-1 text-[11px]">
        <div v-for="metric in metrics" :key="metric" class="flex items-baseline gap-1">
          <dt class="text-muted-foreground">{{ METRIC_LABELS[metric] }}</dt>
          <dd class="tabular-nums">{{ cardMetricValue(card, metric) }}</dd>
        </div>
      </dl>

      <dl class="divide-y overflow-hidden rounded-md border" data-testid="card-checks">
        <div
          v-for="kind in checks"
          :key="kind"
          class="grid gap-1 px-2.5 py-1.5 sm:grid-cols-[7rem_minmax(0,1fr)]"
          :data-check="kind"
        >
          <dt class="text-xs font-medium">{{ checkKindLabel(kind) }}</dt>
          <dd class="min-w-0 text-xs">
            <template v-if="!summaryOf(kind)">
              <span class="font-medium text-muted-foreground">—</span>
              <span class="ml-1 text-[11px] text-muted-foreground">无已加载证据</span>
            </template>

            <template v-else-if="isMixed(summaryOf(kind)!)">
              <span class="font-medium text-muted-foreground">—</span>
              <span class="ml-1 text-[11px] text-warning">版本不一致，未合并</span>
              <span class="mt-0.5 flex flex-wrap gap-1">
                <span
                  v-for="chip in versionChips(summaryOf(kind)!)"
                  :key="chip"
                  class="rounded border border-dashed px-1 py-0 font-mono text-[10px] text-muted-foreground"
                >
                  {{ chip }}
                </span>
              </span>
            </template>

            <template v-else-if="kind === 'html_drawing' && summaryOf(kind)">
              <div class="flex flex-wrap items-center gap-1.5">
                <Badge
                  v-if="summaryOf(kind)!.latestOutcome"
                  :variant="outcomeCopy(summaryOf(kind)!.latestOutcome!).tone"
                  class="px-2 py-0 text-xs"
                >
                  <component :is="outcomeCopy(summaryOf(kind)!.latestOutcome!).icon" aria-hidden="true" />
                  {{ outcomeText(summaryOf(kind)!.latestOutcome!) }}
                </Badge>
                <span
                  v-else
                  class="text-[11px] text-muted-foreground"
                >
                  未测
                </span>
              </div>
              <QualityDrawingPreview
                class="mt-1"
                :round="summaryOf(kind)!.drawingRound"
                :samples="summaryOf(kind)!.drawingSamples"
                :preview="summaryOf(kind)!.drawingPreview"
              />
            </template>

            <template v-else-if="summaryOf(kind)">
              <div class="flex flex-wrap items-center gap-1.5">
                <span
                  class="text-sm font-semibold tabular-nums"
                  :class="valueOf(kind, summaryOf(kind)!) === '—' ? 'text-muted-foreground' : 'text-foreground'"
                >
                  {{ valueOf(kind, summaryOf(kind)!) }}
                </span>
                <Badge
                  v-if="summaryOf(kind)!.latestOutcome"
                  :variant="outcomeCopy(summaryOf(kind)!.latestOutcome!).tone"
                  class="px-2 py-0 text-xs"
                >
                  <component :is="outcomeCopy(summaryOf(kind)!.latestOutcome!).icon" aria-hidden="true" />
                  {{ outcomeText(summaryOf(kind)!.latestOutcome!) }}
                </Badge>
              </div>
              <p class="mt-0.5 text-[11px] text-muted-foreground">{{ hintOf(kind, summaryOf(kind)!) }}</p>
            </template>
          </dd>
        </div>
      </dl>
    </div>
  </article>
</template>
