<script setup lang="ts">
import { computed } from 'vue'
import { CircleSlash, Layers, Pencil, TriangleAlert } from '@lucide/vue'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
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
// 卡头只露模型名和「渠道 · 上游分组」；内部标识收进帮助。
// 测项是卡内横向排列的紧凑指标：短标签 + 数字/状态条 + 结果图标；
// 分母、缺值原因按需在帮助里读。缺失显示“—”，0 保留为 0；版本混合不合并成一个数。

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
  requests: '请求',
  last_seen: '最近',
}

/** 指标短标签；完整名称在帮助里。 */
const SHORT_LABELS: Record<CheckKind, string> = {
  availability: '可用',
  candy: '糖果',
  cache_stability: '缓存',
  model_authenticity: '验真',
  veridrop: 'Veridrop',
  html_drawing: '绘画',
  image_generation: '生图',
}

const TONE_CLASS = {
  success: 'text-success',
  danger: 'text-danger',
  warning: 'text-warning',
  neutral: 'text-muted-foreground',
} as const

const source = computed(() => sourceCopy(props.card.source))
const formal = computed(() => props.card.source === 'authorized_trial')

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
        ? `${summary.candyCorrect}/${summary.candyEvaluated}`
        : '—'
    case 'cache_stability':
      return summary.cacheUnknown ? '—' : `${summary.cacheHits}/${summary.cacheFields}`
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

/** 分母与缺值原因：按需在帮助里读。 */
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
      return '状态条只展示样本状态；悬停或点按查看静态预览（若有）'
  }
}

function versionChips(summary: CardCheckSummary): string[] {
  const chips = summary.versions.map((entry) => `v${entry.version} × ${entry.rounds}`)
  if (summary.bankMixed) {
    chips.push(...summary.bankVersions.map((entry) => `题库 ${entry.version} × ${entry.rounds}`))
  }
  return chips
}

/** 帮助入口的可访问名称：测项 + 结果，不只靠颜色。 */
function helpLabel(kind: CheckKind, summary: CardCheckSummary | null): string {
  const name = checkKindLabel(kind)
  if (!summary) return `${name} 无已加载证据`
  if (isMixed(summary)) return `${name} 版本不一致`
  return summary.latestOutcome ? `${name} ${outcomeText(summary.latestOutcome)}` : name
}

function iconOf(summary: CardCheckSummary | null) {
  if (!summary) return CircleSlash
  if (isMixed(summary)) return TriangleAlert
  return summary.latestOutcome ? outcomeCopy(summary.latestOutcome).icon : CircleSlash
}

function iconClass(summary: CardCheckSummary | null): string {
  if (!summary) return TONE_CLASS.neutral
  if (isMixed(summary)) return TONE_CLASS.warning
  return summary.latestOutcome ? TONE_CLASS[outcomeCopy(summary.latestOutcome).tone] : TONE_CLASS.neutral
}

/** 非通过/未通过的结果给一个短文字（证据不足、未测、不适用…），避免只靠图标。 */
function shortState(summary: CardCheckSummary | null): string | null {
  if (!summary || isMixed(summary) || !summary.latestOutcome) return null
  if (summary.latestOutcome === 'passed' || summary.latestOutcome === 'failed') return null
  return outcomeText(summary.latestOutcome)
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
    <header class="flex items-start justify-between gap-2 px-3 pt-2.5">
      <div class="min-w-0">
        <p class="flex items-center gap-1 text-sm font-semibold">
          <span class="break-all">{{ card.requestModel }}</span>
          <HelpTip label="标识详情" side="bottom">
            <dl class="grid gap-1 font-mono break-all">
              <div v-if="card.catalog">
                <dt class="font-sans text-muted-foreground">渠道 ID</dt>
                <dd>{{ card.catalog.siteId }}</dd>
              </div>
              <div>
                <dt class="font-sans text-muted-foreground">分组键</dt>
                <dd>{{ card.groupId }}</dd>
              </div>
              <div>
                <dt class="font-sans text-muted-foreground">线路</dt>
                <dd>{{ card.lineId }}</dd>
              </div>
              <div>
                <dt class="font-sans text-muted-foreground">映射版本</dt>
                <dd>{{ card.mappingVersion }}</dd>
              </div>
              <div>
                <dt class="font-sans text-muted-foreground">期望模型</dt>
                <dd>{{ card.expectedModel }}</dd>
              </div>
            </dl>
          </HelpTip>
        </p>
        <p class="mt-0.5 text-xs text-muted-foreground" data-testid="card-location">
          <template v-if="card.catalog">
            {{ card.catalog.siteName }} · {{ card.catalog.groupName }}
          </template>
          <template v-else>未关联渠道</template>
        </p>
      </div>
      <div class="flex shrink-0 items-center gap-1">
        <Badge
          :variant="source.tone"
          class="px-1.5 py-0 text-[11px]"
          :title="formal ? undefined : '非正式实测来源'"
        >
          <component :is="source.icon" aria-hidden="true" />
          <span :class="formal ? 'sr-only' : ''">{{ source.text }}</span>
        </Badge>
        <span class="text-[11px] text-muted-foreground tabular-nums">{{ card.rounds }} 轮</span>
        <template v-if="card.catalog">
          <Button
            variant="ghost"
            size="sm"
            class="size-8 min-h-8 p-0"
            data-testid="open-channel-groups"
            aria-label="查看渠道分组"
            title="查看渠道分组"
            @click="openChannel('groups')"
          >
            <Layers aria-hidden="true" />
          </Button>
          <Button
            v-if="canEditChannel"
            variant="ghost"
            size="sm"
            class="size-8 min-h-8 p-0"
            data-testid="open-channel-edit"
            aria-label="编辑渠道"
            title="编辑渠道"
            @click="openChannel('edit')"
          >
            <Pencil aria-hidden="true" />
          </Button>
        </template>
      </div>
    </header>

    <div class="px-3 pt-2 pb-2.5">
      <dl class="flex flex-wrap items-stretch gap-1.5" data-testid="card-checks">
        <div
          v-for="kind in checks"
          :key="kind"
          class="flex min-w-0 items-center gap-1.5 rounded-md border px-2 py-1"
          :data-check="kind"
        >
          <dt class="text-[11px] text-muted-foreground">{{ SHORT_LABELS[kind] }}</dt>
          <dd class="flex min-w-0 items-center gap-1.5 text-sm">
            <template v-if="!summaryOf(kind)">
              <span class="font-medium text-muted-foreground">—</span>
            </template>

            <template v-else-if="isMixed(summaryOf(kind)!)">
              <span class="font-medium text-muted-foreground">—</span>
              <span class="text-[11px] text-warning">版本不一致</span>
            </template>

            <template v-else-if="kind === 'html_drawing'">
              <QualityDrawingPreview
                :round="summaryOf(kind)!.drawingRound"
                :samples="summaryOf(kind)!.drawingSamples"
                :preview="summaryOf(kind)!.drawingPreview"
              />
            </template>

            <template v-else>
              <span
                class="font-semibold tabular-nums"
                :class="valueOf(kind, summaryOf(kind)!) === '—' ? 'text-muted-foreground' : 'text-foreground'"
              >
                {{ valueOf(kind, summaryOf(kind)!) }}
              </span>
              <span v-if="shortState(summaryOf(kind))" class="text-[11px] text-muted-foreground">
                {{ shortState(summaryOf(kind)) }}
              </span>
            </template>

            <HelpTip :label="helpLabel(kind, summaryOf(kind))" side="bottom" align="center">
              <template #icon>
                <component
                  :is="iconOf(summaryOf(kind))"
                  class="size-4"
                  :class="iconClass(summaryOf(kind))"
                  aria-hidden="true"
                />
              </template>
              <p class="font-medium text-foreground">{{ checkKindLabel(kind) }}</p>
              <template v-if="!summaryOf(kind)">
                <p>无已加载证据</p>
              </template>
              <template v-else-if="isMixed(summaryOf(kind)!)">
                <p>版本不一致，未合并</p>
                <p class="mt-1 flex flex-wrap gap-1">
                  <span
                    v-for="chip in versionChips(summaryOf(kind)!)"
                    :key="chip"
                    class="rounded border border-dashed px-1 py-0 font-mono text-[10px]"
                  >
                    {{ chip }}
                  </span>
                </p>
              </template>
              <template v-else>
                <p>{{ hintOf(kind, summaryOf(kind)!) }}</p>
                <p v-if="summaryOf(kind)!.latestOutcome">
                  最近结果：{{ outcomeText(summaryOf(kind)!.latestOutcome!) }}
                </p>
              </template>
            </HelpTip>
          </dd>
        </div>

        <div
          v-for="metric in metrics"
          :key="metric"
          class="flex items-center gap-1 px-1 text-[11px] text-muted-foreground"
        >
          <dt>{{ METRIC_LABELS[metric] }}</dt>
          <dd class="tabular-nums text-foreground">{{ cardMetricValue(card, metric) }}</dd>
        </div>
      </dl>
    </div>
  </article>
</template>
