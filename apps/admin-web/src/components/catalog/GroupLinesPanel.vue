<script setup lang="ts">
import { computed } from 'vue'
import { CircleCheck, CircleHelp, CircleX, FlaskConical, ListFilter, LoaderCircle, PackageCheck, PackageX, SquarePen } from '@lucide/vue'
import type { ModelLine } from '@/api/catalog'
import type { TestPlan } from '@/api/intake'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import type { GateSite, LineOutcome, useGroupIntake } from '@/composables/useGroupIntake'
import { blockReason } from '@/composables/useGroupIntake'
import { listingStatus, quoteStatus, rankLines } from '@/lib/catalog-format'
import { reasonList } from '@/lib/intake-format'
import QuoteDisplay from './QuoteDisplay.vue'
import StatusBadge from './StatusBadge.vue'

// 本组模型线路：倍率优先，逐线勾选后走现有手动入队契约。
// 任务通过后只进入待管理员确认；这里的任何结果都不是同步，
// 也不会给未收录、未授权、未上架或报价不可比的线路开放入口。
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
  /** 只有服务端确认当前管理员时才显示这条线路的资料编辑入口。 */
  canEditMetadata?: boolean
}>()

const emit = defineEmits<{
  'manual-intake': [line: ModelLine]
  'show-model': [modelKey: string]
  'edit-metadata': [line: ModelLine]
}>()

const ranked = computed(() => rankLines(props.lines))
const selectedCount = computed(() => props.lines.filter((line) => props.intake.selected.value.has(line.id)).length)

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
    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="text-xs font-medium text-muted-foreground">模型线路（{{ lines.length }}）</p>
      <div v-if="lines.length" class="flex flex-wrap items-center gap-2">
        <Button type="button" variant="ghost" size="sm" :disabled="intake.sending.value" @click="intake.selectAll(lines, site)">
          选择全部可选线路
        </Button>
        <Button type="button" variant="ghost" size="sm" :disabled="intake.sending.value || selectedCount === 0" @click="intake.clearSelection()">
          清除选择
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
    <p class="mt-1 text-xs text-muted-foreground">
      每条线路独立处理：已受理、被拒绝、结果未知分别显示。试测通过后只进入待管理员确认，不是同步。
    </p>

    <ul v-if="ranked.length" class="mt-2 divide-y border-y">
      <li v-for="line in ranked" :key="line.id" class="flex items-start gap-3 py-3">
        <Checkbox
          class="mt-1"
          :aria-label="`选择 ${line.model_name}`"
          :model-value="intake.selected.value.has(line.id)"
          :disabled="!intake.canSelect(line, site) && !intake.selected.value.has(line.id)"
          @update:model-value="intake.toggle(line, site)"
        />
        <div class="grid min-w-0 flex-1 gap-2 sm:grid-cols-[minmax(0,8rem)_minmax(0,1fr)]">
          <QuoteDisplay :quote="line.quote" compact />
          <div class="min-w-0">
            <p class="text-sm font-medium break-words text-foreground">{{ line.model_name }}</p>
            <p class="font-mono text-xs break-all text-muted-foreground">{{ line.model_key }}</p>
            <div class="mt-1 flex flex-wrap gap-1">
              <StatusBadge :tone="listingStatus(line.listed).tone" :icon="line.listed ? PackageCheck : PackageX">
                {{ listingStatus(line.listed).text }}
              </StatusBadge>
              <StatusBadge :tone="quoteStatus(line.quote.state).tone">{{ quoteStatus(line.quote.state).text }}</StatusBadge>
            </div>
            <p v-if="blockReason(line, site) && !intake.outcomes.value[line.id]" class="mt-1 text-xs text-muted-foreground">
              {{ blockReason(line, site) }}
            </p>
            <StatusBadge
              v-if="intake.outcomes.value[line.id]"
              class="mt-1"
              :tone="outcomeView(intake.outcomes.value[line.id]!).tone"
              :icon="outcomeView(intake.outcomes.value[line.id]!).icon"
            >
              {{ outcomeView(intake.outcomes.value[line.id]!).text }}
            </StatusBadge>
            <div class="mt-1 flex flex-wrap gap-3 text-xs">
              <button
                type="button"
                class="inline-flex min-h-9 items-center gap-1 underline underline-offset-4"
                :aria-label="`把 ${line.model_name} 手动加入试测`"
                @click="emit('manual-intake', line)"
              >
                <FlaskConical class="size-4" aria-hidden="true" />
                单独试测
              </button>
              <button
                type="button"
                class="inline-flex min-h-9 items-center gap-1 underline underline-offset-4"
                :aria-label="`查看 ${line.model_name} 的全部线路`"
                :title="`只看 ${line.model_name} 的全部线路`"
                @click="emit('show-model', line.model_key)"
              >
                <ListFilter class="size-4" aria-hidden="true" />
                全部线路
              </button>
              <button
                v-if="canEditMetadata"
                type="button"
                class="inline-flex min-h-9 items-center gap-1 underline underline-offset-4"
                :aria-label="`编辑线路资料：${line.model_name}`"
                @click="emit('edit-metadata', line)"
              >
                <SquarePen class="size-4" aria-hidden="true" />
                编辑线路资料
              </button>
            </div>
          </div>
        </div>
      </li>
    </ul>
    <p v-else class="mt-1 text-sm text-muted-foreground">该分组还没有记录模型线路。</p>
  </div>
</template>
