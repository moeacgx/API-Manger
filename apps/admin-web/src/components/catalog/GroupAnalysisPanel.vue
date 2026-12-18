<script setup lang="ts">
import { useCatalogRuleLabel } from '@/lib/catalog-rule-labels'
import { computed } from 'vue'
import {
  CircleCheck,
  CircleHelp,
  CircleMinus,
  Clock,
  FlaskConical,
  LoaderCircle,
  RefreshCw,
  TriangleAlert,
  type LucideIcon,
} from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { Verdict } from '@/api/taxonomy'
import { isAnalysisExpired, type AnalysisAttempt } from '@/composables/useGroupAnalysis'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatTimestamp } from '@/lib/catalog-format'
import { analysisDecisionStatus } from '@/lib/discovery-format'
import StatusBadge from './StatusBadge.vue'

// 显式分类分析：展示最近一次本轮结果。当前提供者是离线夹具，
// 结果只是建议，不自动确认分类、不入队、不试测。
const ruleLabel = useCatalogRuleLabel()

const props = defineProps<{
  attempt: AnalysisAttempt | null
  policyVersion: number | null
  labels?: Record<string, string>
  /** 当前时间（毫秒）；测试注入，默认取系统时间。 */
  now?: number
}>()

const emit = defineEmits<{ analyze: []; 'analyze-new': []; reload: [] }>()

const icons: Record<Verdict, LucideIcon> = {
  match: CircleCheck,
  no_match: CircleMinus,
  insufficient: CircleHelp,
}

const phase = computed(() => props.attempt?.phase ?? null)
const result = computed(() => props.attempt?.result ?? null)
const expired = computed(() =>
  result.value ? isAnalysisExpired(result.value.receipt.expires_at, props.now ?? Date.now()) : false,
)
const failure = computed(() => (props.attempt?.error ? describeCatalogError(props.attempt.error) : null))
const sending = computed(() => phase.value === 'sending')
const missingPolicy = computed(() => props.policyVersion === null)

function label(key: string): string {
  return props.labels?.[key] ?? ruleLabel(key, '规则名称暂不可用')
}
</script>

<template>
  <section aria-label="分类分析" class="space-y-3">
    <p class="text-xs text-muted-foreground">
      分析提供者是离线夹具（deterministic_fixture）：没有调用真实模型，结果不是实测，
      也不会自动确认分类、加入试测或同步。
    </p>

    <Alert v-if="phase === 'unknown'" variant="warning">
      <Clock class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
      <AlertDescription>
        结果未知：服务端可能已经受理。请用同一操作键核对，不要换新键重发。
      </AlertDescription>
    </Alert>
    <Alert v-else-if="phase === 'conflict'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>版本冲突：分组或政策已变化</AlertTitle>
        <AlertDescription>
          {{ failure?.detail }} 上一轮草案保留在下方供参考；请先人工重读最新版本，再决定是否重新分析。
        </AlertDescription>
      </div>
    </Alert>
    <Alert v-else-if="phase === 'rejected' && failure" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ failure.title }}</AlertTitle>
        <AlertDescription>{{ failure.detail }}</AlertDescription>
      </div>
    </Alert>

    <p v-if="missingPolicy" class="text-xs text-foreground">
      还没有读到分类政策版本，暂时不能发起分析。
    </p>

    <div class="flex flex-wrap items-center gap-2">
      <Button
        v-if="phase !== 'conflict' && (phase === null || phase === 'sending' || phase === 'unknown' || phase === 'rejected')"
        type="button"
        size="sm"
        data-action="analyze"
        :disabled="sending || missingPolicy"
        @click="emit('analyze')"
      >
        <LoaderCircle v-if="sending" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <FlaskConical v-else aria-hidden="true" />
        {{ sending ? '分析中' : phase === 'unknown' ? '用同一操作键核对' : '运行显式分析' }}
      </Button>
      <Button
        v-if="phase === 'accepted'"
        type="button"
        variant="outline"
        size="sm"
        data-action="analyze-new"
        :disabled="missingPolicy"
        @click="emit('analyze-new')"
      >
        <RefreshCw aria-hidden="true" />
        发起新分析
      </Button>
      <Button
        v-if="phase === 'conflict'"
        type="button"
        variant="outline"
        size="sm"
        data-action="reload"
        @click="emit('reload')"
      >
        <RefreshCw aria-hidden="true" />
        重新读取最新版本
      </Button>
    </div>

    <div v-if="result" class="space-y-2">
      <p class="text-xs text-muted-foreground">
        本轮有效至 {{ formatTimestamp(result.receipt.expires_at) }}
        <template v-if="expired">（已过期）</template>
      </p>
      <ul class="divide-y rounded-md border">
        <li v-for="decision in result.response.decisions" :key="`${decision.kind}:${decision.key}`" class="p-2">
          <div class="flex flex-wrap items-center gap-2">
            <span class="text-sm font-medium text-foreground">{{ label(decision.key) }}</span>
            <StatusBadge
              :tone="analysisDecisionStatus(decision, expired).tone"
              :icon="expired ? Clock : icons[decision.verdict]"
            >
              {{ analysisDecisionStatus(decision, expired).text }}
            </StatusBadge>
          </div>
          <p class="mt-1 text-sm break-words text-foreground">{{ decision.reason }}</p>
          <p v-if="decision.evidence_keys.length" class="mt-0.5 font-mono text-xs break-all text-muted-foreground">
            证据：{{ decision.evidence_keys.join('、') }}
          </p>
          <p v-else class="mt-0.5 text-xs text-muted-foreground">没有引用证据</p>
        </li>
      </ul>
    </div>
  </section>
</template>
