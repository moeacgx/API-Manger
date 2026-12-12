<script setup lang="ts">
import { computed } from 'vue'
import {
  CircleSlash,
  FlaskConical,
  LoaderCircle,
  PencilLine,
  Play,
  RefreshCw,
  ShieldOff,
  TriangleAlert,
} from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { PlanDetailState } from '@/composables/useQuality'
import { QualityApiError, type PlanSpec, type Selection } from '@/api/quality'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import {
  checkKindLabel,
  formatBudget,
  formatInt,
  formatPeriodic,
  formatSeconds,
  planEnabledCopy,
  type CopyWithIcon,
} from '@/lib/quality-format'

// 当前方案：第一屏先看名称、状态、版本、周期和预算耗用。
// 名称与分组来自本次目录检索；方案 DTO 只保存稳定线路/分组标识。

const props = defineProps<{
  state: PlanDetailState
  selectedKey: string | null
  lineNames: Record<string, string>
  busy: boolean
  /** 为什么现在不能手动执行；null 表示可以。 */
  executeBlocker: 'live' | 'unknown' | 'sending' | null
}>()

const emit = defineEmits<{
  edit: []
  toggle: []
  execute: []
  refresh: []
}>()

const plan = computed(() => props.state.plan)
const spec = computed<PlanSpec | null>(() => plan.value?.spec ?? null)
// 只在有 spec 时渲染；给一个非空兜底，避免模板里用非空断言。
const enabledCopy = computed<CopyWithIcon>(() =>
  spec.value
    ? planEnabledCopy(spec.value)
    : { text: '未启用', tone: 'neutral', icon: CircleSlash },
)

const reservedPercent = computed(() => {
  if (!plan.value) return 0
  const limit = plan.value.spec.plan_budget.requests
  if (limit <= 0) return 0
  return Math.min(100, Math.round((plan.value.reserved.requests / limit) * 100))
})

const requiredChecks = computed(() =>
  spec.value
    ? spec.value.selections.reduce(
        (total, selection) =>
          total + selection.checks.filter((check) => check.required).length,
        0,
      )
    : 0,
)

function lineTitle(selection: Selection): string {
  return props.lineNames[selection.line_id] ?? selection.line_id
}

function lineHasName(selection: Selection): boolean {
  return Boolean(props.lineNames[selection.line_id])
}

function checkLabel(selection: Selection): string {
  return `${selection.checks.filter((check) => check.required).length} 必测 / ${
    selection.checks.length
  } 项`
}

function errorCopy() {
  return describeQualityError(props.state.error)
}

// 只有 403 才是范围问题；401 是会话失效，不能混称“没有权限”。
const forbidden = computed(() => {
  const error = props.state.error
  return (
    props.state.phase === 'error' &&
    error instanceof QualityApiError &&
    error.kind === 'forbidden'
  )
})

const executeLabel = computed(() => {
  switch (props.executeBlocker) {
    case 'live':
      return '等待当前执行结束'
    case 'unknown':
      return '先处理未确认回执'
    case 'sending':
      return '提交中…'
    default:
      return '手动执行'
  }
})

const executeTitle = computed(() => {
  switch (props.executeBlocker) {
    case 'live':
      return '当前执行仍在进行，避免重复计费'
    case 'unknown':
      return '回执未确认；请先在执行面板按原操作键重放'
    case 'sending':
      return '执行正在提交'
    default:
      return undefined
  }
})
</script>

<template>
  <section aria-labelledby="plan-heading" class="space-y-4">
    <div
      v-if="!selectedKey"
      class="rounded-lg border border-dashed bg-card p-6 text-center"
    >
      <FlaskConical class="mx-auto size-6 text-muted-foreground" aria-hidden="true" />
      <p class="mt-2 font-medium">选择或新建一个正式方案</p>
      <p class="mx-auto mt-1 max-w-prose text-sm text-muted-foreground">
        正式方案在独立质量队列上运行真实测项；它与「渠道入库」里的 M1 确定性模拟试测不是同一条链路。
      </p>
    </div>

    <div
      v-else-if="state.phase === 'loading' && !plan"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-4 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取方案详情…
    </div>

    <Alert v-else-if="state.phase === 'error' && !plan" variant="destructive">
      <component
        :is="forbidden ? ShieldOff : TriangleAlert"
        class="mt-0.5 size-5 shrink-0 text-danger"
        aria-hidden="true"
      />
      <div class="grid gap-1">
        <AlertTitle>{{ forbidden ? '没有这个方案的范围权限' : errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div v-if="isQualityRetryable(state.error)" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('refresh')">重试</Button>
        </div>
      </div>
    </Alert>

    <template v-else-if="plan && spec">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="min-w-0">
          <div class="flex flex-wrap items-center gap-2">
            <h2 id="plan-heading" class="text-xl font-semibold tracking-tight break-words">
              {{ spec.name }}
            </h2>
            <Badge :variant="enabledCopy.tone">
              <component :is="enabledCopy.icon" aria-hidden="true" />
              {{ enabledCopy.text }}
            </Badge>
            <span class="text-sm text-muted-foreground tabular-nums">v{{ plan.version }}</span>
          </div>
          <p class="mt-1 font-mono text-xs break-all text-muted-foreground">{{ plan.key }}</p>
        </div>

        <div class="flex flex-wrap items-center gap-2">
          <Button variant="ghost" size="sm" :disabled="busy" @click="emit('refresh')">
            <RefreshCw aria-hidden="true" />
            刷新
          </Button>
          <Button variant="outline" size="sm" :disabled="busy" @click="emit('edit')">
            <PencilLine aria-hidden="true" />
            编辑
          </Button>
          <Button variant="outline" size="sm" :disabled="busy" @click="emit('toggle')">
            {{ spec.enabled ? '停用' : '启用' }}
          </Button>
          <Button
            size="sm"
            :disabled="busy || executeBlocker !== null"
            :title="executeTitle"
            @click="emit('execute')"
          >
            <Play aria-hidden="true" />
            {{ executeLabel }}
          </Button>
        </div>
      </div>

      <!-- 关键数字集中在一处，不再平铺成同样式卡片。 -->
      <dl class="grid grid-cols-2 divide-y rounded-lg border bg-card sm:grid-cols-4 sm:divide-x sm:divide-y-0">
        <div class="p-4">
          <dt class="text-xs font-medium text-muted-foreground">轮次</dt>
          <dd class="mt-1 text-2xl font-semibold tabular-nums">{{ spec.rounds }}</dd>
          <p class="mt-0.5 text-xs text-muted-foreground">
            观察窗 ≥ {{ formatSeconds(spec.minimum_observation_seconds) }}
          </p>
        </div>
        <div class="p-4">
          <dt class="text-xs font-medium text-muted-foreground">线路</dt>
          <dd class="mt-1 text-2xl font-semibold tabular-nums">{{ spec.selections.length }}</dd>
          <p class="mt-0.5 text-xs text-muted-foreground">{{ requiredChecks }} 个必测项</p>
        </div>
        <div class="p-4">
          <dt class="text-xs font-medium text-muted-foreground">已预留请求</dt>
          <dd class="mt-1 text-2xl font-semibold tabular-nums">
            {{ formatInt(plan.reserved.requests) }}
            <span class="text-sm font-normal text-muted-foreground">
              / {{ formatInt(spec.plan_budget.requests) }}
            </span>
          </dd>
          <div
            class="mt-2 h-1.5 overflow-hidden rounded-full bg-muted"
            role="progressbar"
            :aria-valuenow="reservedPercent"
            aria-valuemin="0"
            aria-valuemax="100"
            :aria-label="`计划预算已使用 ${reservedPercent}%`"
          >
            <div class="h-full rounded-full bg-primary" :style="{ width: `${reservedPercent}%` }" />
          </div>
        </div>
        <div class="p-4">
          <dt class="text-xs font-medium text-muted-foreground">周期</dt>
          <dd class="mt-1 text-lg font-semibold">{{ formatPeriodic(spec) }}</dd>
          <p class="mt-0.5 text-xs text-muted-foreground">
            并发 {{ spec.maximum_concurrency }} · 每轮 {{ spec.round_requests }} 请求
          </p>
        </div>
      </dl>

      <div class="grid gap-1 text-xs text-muted-foreground sm:grid-cols-2">
        <p>计划预算：{{ formatBudget(spec.plan_budget) }}</p>
        <p>已预留：{{ formatBudget(plan.reserved) }}</p>
        <p>线路预算：{{ formatBudget(spec.line_budget) }}</p>
        <p>
          缓存策略：{{
            spec.cache_policy
              ? `至少 ${spec.cache_policy.minimum_hits} 次命中，延迟 ≤ ${spec.cache_policy.maximum_latency_ms} 毫秒`
              : '未设置'
          }}
        </p>
      </div>

      <div class="border-t pt-4">
        <h3 class="text-sm font-semibold">
          线路与测项
          <span class="font-normal text-muted-foreground">（{{ spec.selections.length }}）</span>
        </h3>
        <ul class="mt-2 divide-y">
          <li
            v-for="selection in spec.selections"
            :key="selection.line_id"
            class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 py-2"
          >
            <div class="min-w-0">
              <p class="truncate text-sm font-medium">
                {{ lineTitle(selection) }}
                <span
                  v-if="lineHasName(selection)"
                  class="ml-1 font-mono text-xs font-normal text-muted-foreground"
                >
                  {{ selection.line_id }}
                </span>
              </p>
              <p class="font-mono text-xs break-all text-muted-foreground">
                分组 {{ selection.group_id }}
              </p>
            </div>
            <div class="flex flex-wrap gap-1.5">
              <Badge
                v-for="check in selection.checks"
                :key="check.kind"
                variant="neutral"
                class="px-2 py-0 text-xs"
                :class="check.required ? '' : 'text-muted-foreground'"
              >
                {{ checkKindLabel(check.kind) }} · {{ check.required ? '必测' : '可选' }} ·
                {{ check.samples }}/{{ check.minimum_samples }}
              </Badge>
              <span class="sr-only">{{ checkLabel(selection) }}</span>
            </div>
          </li>
        </ul>
        <p class="mt-2 text-xs text-muted-foreground">
          方案只保存目录线路与分组标识；名称在编辑器里从目录检索时显示。线路是否已登记为受信目标由服务端判定，
          会出现在执行回执的阻断原因里。
        </p>
      </div>
    </template>
  </section>
</template>
