<script setup lang="ts">
import { computed } from 'vue'
import {
  CircleCheck,
  CircleHelp,
  CircleX,
  FlaskConical,
  ListFilter,
  LoaderCircle,
  PackageX,
  SquarePen,
} from '@lucide/vue'
import type { ModelLine } from '@/api/catalog'
import type { TestPlan } from '@/api/intake'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { HelpTip } from '@/components/ui/help'
import type { GateSite, LineOutcome, useGroupIntake } from '@/composables/useGroupIntake'
import { blockReason } from '@/composables/useGroupIntake'
import { formatNominal, formatPriceBasis, quotePrimary, rankLines } from '@/lib/catalog-format'
import { reasonList } from '@/lib/intake-format'
import StatusBadge from './StatusBadge.vue'

// 已有分组里的模型：倍率与计价口径先扫读，逐条勾选后走现有手动入队契约。
// 任务通过后只进入待管理员确认；这里的任何结果都不是同步，
// 也不会给未收录、未授权、未上架或报价不可比的模型开放入口。
// 只显示会改变决定的状态（未上架、报价待核对、试测结果），通过路径不重复贴标签。
const DEFAULT_PLAN: TestPlan = {
  key: 'm1_simulation',
  version: 1,
  executor: 'deterministic_simulation',
  rounds: 3,
  checks: ['availability', 'text_authenticity'],
}

const props = defineProps<{
  lines: ModelLine[]
  site: GateSite
  intake: ReturnType<typeof useGroupIntake>
  plan?: TestPlan
  /** 只有服务端确认当前管理员时才显示这个模型的资料编辑入口。 */
  canEditMetadata?: boolean
}>()

const emit = defineEmits<{
  'manual-intake': [line: ModelLine]
  'open-quality': [modelKey: string]
  'show-model': [modelKey: string]
  'edit-metadata': [line: ModelLine]
}>()

const ranked = computed(() => rankLines(props.lines))
const selectedCount = computed(() => props.lines.filter((line) => props.intake.selected.value.has(line.id)).length)

/** 折算倍率是主值；不可比时只给原因，不补 0。 */
function quoteView(line: ModelLine) {
  return quotePrimary(line.quote)
}

/** 简短上游计价上下文：标称倍率与币种 · 计费口径，缺项不猜。 */
function quoteContext(line: ModelLine): string | null {
  const parts = [formatNominal(line.quote), formatPriceBasis(line.quote)].filter(
    (part): part is string => !!part,
  )
  if (parts.length) return parts.join(' · ')
  return line.quote.state === 'comparable' ? '币种或计费口径待核对' : null
}

function outcomeView(outcome: LineOutcome) {
  if (outcome.phase === 'accepted') {
    return {
      tone: 'success' as const,
      icon: CircleCheck,
      text: outcome.created
        ? '已受理：新建任务，通过后只进入待管理员确认'
        : '已受理：沿用同一方案的已有任务，没有重复创建',
    }
  }
  if (outcome.phase === 'rejected') {
    return {
      tone: 'warning' as const,
      icon: CircleX,
      text: outcome.reasons.length ? `被拒绝：${reasonList(outcome.reasons)}` : '被拒绝：整次请求未被服务端接受',
    }
  }
  return { tone: 'warning' as const, icon: CircleHelp, text: '结果未知：不要重复提交，请到渠道入库页核对任务' }
}

function submit() {
  void props.intake.submit(props.lines, props.site, props.plan ?? DEFAULT_PLAN)
}
</script>

<template>
  <div class="mt-3">
    <div class="flex flex-wrap items-center gap-x-2 gap-y-2">
      <div class="flex items-center gap-1.5">
        <p class="text-xs font-medium text-foreground">模型（{{ lines.length }}）</p>
        <HelpTip label="分组模型试测说明">
          每条模型独立处理：已受理、被拒绝、结果未知分别显示。试测通过后只进入待管理员确认，不是同步；未上架或报价不可比的模型不能勾选。
        </HelpTip>
      </div>
      <div v-if="lines.length" class="flex flex-wrap items-center gap-1.5">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          :disabled="intake.sending.value"
          @click="intake.selectAll(lines, site)"
        >
          全选
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          :disabled="intake.sending.value || selectedCount === 0"
          @click="intake.clearSelection()"
        >
          清除
        </Button>
        <Button
          type="button"
          size="sm"
          data-action="submit-intake"
          :disabled="intake.sending.value || selectedCount === 0"
          @click="submit"
        >
          <LoaderCircle v-if="intake.sending.value" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          <FlaskConical v-else aria-hidden="true" />
          加入试测（{{ selectedCount }} 条）
        </Button>
      </div>
    </div>

    <ul v-if="ranked.length" class="mt-2 divide-y border-y">
      <li
        v-for="line in ranked"
        :key="line.id"
        class="flex items-start gap-2.5 py-2.5"
        :data-model-key="line.model_key"
      >
        <Checkbox
          class="mt-1.5"
          :aria-label="`选择 ${line.model_name}`"
          :model-value="intake.selected.value.has(line.id)"
          :disabled="!intake.canSelect(line, site) && !intake.selected.value.has(line.id)"
          @update:model-value="intake.toggle(line, site)"
        />
        <div class="min-w-0 flex-1">
          <div class="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
            <span
              class="text-[13px] font-medium break-words text-foreground"
              :title="`${line.model_name}（${line.model_key}）`"
            >
              {{ line.model_name }}
            </span>
            <span v-if="quoteView(line).value" class="text-[13px] font-semibold tabular-nums text-foreground">
              {{ quoteView(line).value }}<span class="sr-only">折算倍率</span>
            </span>
            <span v-else class="text-[11px] font-medium text-warning">{{ quoteView(line).gap }}</span>
            <span
              class="hidden max-w-[14rem] truncate font-mono text-[11px] text-muted-foreground/70 sm:inline"
            >
              {{ line.model_key }}
            </span>
          </div>
          <p v-if="quoteContext(line)" class="mt-0.5 text-[11px] break-words text-muted-foreground">
            {{ quoteContext(line) }}
          </p>

          <div v-if="!line.listed || intake.outcomes.value[line.id]" class="mt-1 flex flex-wrap gap-1">
            <StatusBadge v-if="!line.listed" tone="neutral" :icon="PackageX">未上架</StatusBadge>
            <StatusBadge
              v-if="intake.outcomes.value[line.id]"
              :tone="outcomeView(intake.outcomes.value[line.id]!).tone"
              :icon="outcomeView(intake.outcomes.value[line.id]!).icon"
            >
              {{ outcomeView(intake.outcomes.value[line.id]!).text }}
            </StatusBadge>
          </div>
          <p
            v-if="blockReason(line, site) && !intake.outcomes.value[line.id]"
            class="mt-1 text-[11px] text-muted-foreground"
          >
            {{ blockReason(line, site) }}
          </p>

          <div class="mt-1.5 flex flex-wrap items-center gap-x-1 gap-y-1">
            <Button
              variant="ghost"
              size="sm"
              :aria-label="`把 ${line.model_name} 手动加入试测`"
              @click="emit('manual-intake', line)"
            >
              <FlaskConical aria-hidden="true" />
              单独试测
            </Button>
            <Button variant="ghost" size="sm" :aria-label="`在模型测试中查找 ${line.model_name}`" @click="emit('open-quality', line.model_key)">
              在模型测试中查找
            </Button>
            <Button
              variant="ghost"
              size="sm"
              :aria-label="`查看 ${line.model_name} 的分组`"
              @click="emit('show-model', line.model_key)"
            >
              <ListFilter aria-hidden="true" />
              查看该模型的分组
            </Button>
            <Button
              v-if="canEditMetadata"
              variant="ghost"
              size="sm"
              :aria-label="`编辑模型资料：${line.model_name}`"
              @click="emit('edit-metadata', line)"
            >
              <SquarePen aria-hidden="true" />
              编辑模型资料
            </Button>
          </div>
        </div>
      </li>
    </ul>
    <p v-else class="mt-1 text-sm text-muted-foreground">这个分组还没有记录模型。</p>
  </div>
</template>
