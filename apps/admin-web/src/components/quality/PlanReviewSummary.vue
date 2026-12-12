<script setup lang="ts">
import { computed } from 'vue'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { PlanDraft, SelectionDraft } from '@/lib/quality-draft'
import {
  checkKindLabel,
  formatCnyFromMicros,
  formatInt,
} from '@/lib/quality-format'

// 复核页只做两件事：把将要提交的内容摘要清楚，并给每一节一个明确的修改入口。
// 这里不发请求、不保存、不启用；数值原样显示，未填写就是“—”。

type ReviewEditStep =
  | 'name'
  | 'key'
  | 'objects'
  | 'checks'
  | 'enabled'
  | 'execution'
  | 'budget'

const props = defineProps<{
  mode: 'create' | 'edit'
  planKey: string
  baseVersion: number
  draft: PlanDraft
}>()

const emit = defineEmits<{ edit: [step: ReviewEditStep, lineId?: string] }>()

const activeChecks = (selection: SelectionDraft) =>
  selection.checks.filter((check) => check.mode !== 'off')

function numeric(value: string): number | null {
  const text = value.trim()
  if (!/^\d+$/.test(text)) return null
  const parsed = Number(text)
  return Number.isSafeInteger(parsed) ? parsed : null
}

function amount(value: string): string {
  const parsed = numeric(value)
  return parsed === null ? value.trim() || '—' : formatInt(parsed)
}

function cost(value: string): string {
  const parsed = numeric(value)
  return parsed === null ? value.trim() || '—' : formatCnyFromMicros(parsed)
}

function seconds(value: string): string {
  return value.trim() === '' ? '—' : `${value.trim()} 秒`
}

const periodicText = computed(() =>
  props.draft.periodic_seconds.trim() === ''
    ? '仅手动'
    : `每 ${props.draft.periodic_seconds.trim()} 秒`,
)

const cacheText = computed(() =>
  props.draft.cache_enabled
    ? `开启 · 命中 ≥ ${amount(props.draft.cache_minimum_hits)} 次 · 延迟 ≤ ${amount(
        props.draft.cache_maximum_latency_ms,
      )} 毫秒`
    : '关闭',
)
</script>

<template>
  <div class="space-y-3">
    <section class="rounded-lg border bg-card">
      <header class="flex flex-wrap items-start justify-between gap-2 border-b p-3">
        <div class="min-w-0">
          <h3 class="text-sm font-semibold">基本信息</h3>
          <p class="text-xs text-muted-foreground">
            稳定键是方案身份与预算累计键；保存后不可更改。
          </p>
        </div>
        <div class="flex flex-wrap gap-1">
          <Button type="button" variant="ghost" size="sm" @click="emit('edit', 'name')">
            修改名称
          </Button>
          <Button
            v-if="mode === 'create'"
            type="button"
            variant="ghost"
            size="sm"
            @click="emit('edit', 'key')"
          >
            修改稳定键
          </Button>
          <Button type="button" variant="ghost" size="sm" @click="emit('edit', 'enabled')">
            修改启停
          </Button>
        </div>
      </header>
      <dl class="grid gap-2 p-3 text-sm">
        <div class="flex flex-wrap gap-x-2">
          <dt class="text-muted-foreground">名称</dt>
          <dd class="min-w-0 break-words">{{ draft.name.trim() || '未填写' }}</dd>
        </div>
        <div class="flex flex-wrap gap-x-2">
          <dt class="text-muted-foreground">稳定键</dt>
          <dd class="min-w-0 font-mono break-all">{{ planKey || '未填写' }}</dd>
        </div>
        <div class="flex flex-wrap items-center gap-x-2">
          <dt class="text-muted-foreground">保存后状态</dt>
          <dd>
            <Badge :variant="draft.enabled ? 'success' : 'neutral'">
              {{ draft.enabled ? '已启用' : '已停用' }}
            </Badge>
          </dd>
        </div>
        <div v-if="mode === 'edit'" class="flex flex-wrap gap-x-2">
          <dt class="text-muted-foreground">版本</dt>
          <dd class="tabular-nums">v{{ baseVersion }} → v{{ baseVersion + 1 }}</dd>
        </div>
        <div v-else class="flex flex-wrap gap-x-2">
          <dt class="text-muted-foreground">版本</dt>
          <dd>首次保存将创建 v1</dd>
        </div>
      </dl>
    </section>

    <section class="rounded-lg border bg-card">
      <header class="flex flex-wrap items-start justify-between gap-2 border-b p-3">
        <div class="min-w-0">
          <h3 class="text-sm font-semibold">测试对象与测项</h3>
          <p class="text-xs text-muted-foreground">
            {{ draft.selections.length }} 条线路；每条至少一个必测项，未使用的测项不会提交。
          </p>
        </div>
        <Button type="button" variant="ghost" size="sm" @click="emit('edit', 'objects')">
          修改对象
        </Button>
      </header>

      <ul v-if="draft.selections.length > 0" class="divide-y">
        <li v-for="selection in draft.selections" :key="selection.line_id" class="p-3">
          <div class="flex flex-wrap items-start justify-between gap-2">
            <div class="min-w-0">
              <p class="truncate text-sm font-medium">
                {{ selection.model_name || selection.line_id }}
              </p>
              <p class="font-mono text-xs break-all text-muted-foreground">
                {{ selection.line_id }}
              </p>
              <p class="text-xs text-muted-foreground">
                {{ selection.site_name || '未命名站点' }} /
                {{ selection.group_name || '未命名分组' }} · 分组
                <span class="font-mono">{{ selection.group_id }}</span>
              </p>
            </div>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              @click="emit('edit', 'checks', selection.line_id)"
            >
              修改测项
            </Button>
          </div>

          <ul
            v-if="activeChecks(selection).length > 0"
            class="mt-2 flex flex-wrap gap-1.5"
            :aria-label="`${selection.model_name || selection.line_id} 的测项`"
          >
            <li
              v-for="check in activeChecks(selection)"
              :key="check.kind"
              class="inline-flex flex-wrap items-center gap-x-1.5 rounded-md border px-2 py-1 text-xs"
            >
              <span class="font-medium">{{ checkKindLabel(check.kind) }}</span>
              <span class="text-muted-foreground">
                {{ check.mode === 'required' ? '必测' : '可选' }} · 样本
                {{ check.samples.trim() || '—' }} / 最少
                {{ check.minimum_samples.trim() || '—' }}
              </span>
            </li>
          </ul>
          <p v-else class="mt-2 text-xs text-danger">
            还没有选择测项；这条线路至少需要一个必测项。
          </p>
        </li>
      </ul>
      <p v-else class="p-3 text-sm text-muted-foreground">
        还没有测试对象；回到上一步从目录加入线路。
      </p>
    </section>

    <section class="rounded-lg border bg-card">
      <header class="flex flex-wrap items-start justify-between gap-2 border-b p-3">
        <div class="min-w-0">
          <h3 class="text-sm font-semibold">执行参数</h3>
          <p class="text-xs text-muted-foreground">
            控制发送节奏、观察窗与超时；不修改就沿用当前草稿值。
          </p>
        </div>
        <Button type="button" variant="ghost" size="sm" @click="emit('edit', 'execution')">
          调整执行参数
        </Button>
      </header>
      <dl class="grid gap-2 p-3 text-xs sm:grid-cols-2">
        <div>
          <dt class="text-muted-foreground">轮次与间隔</dt>
          <dd>{{ draft.rounds.trim() || '—' }} 轮 · 间隔 {{ seconds(draft.interval_seconds) }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">观察窗</dt>
          <dd>
            最小 {{ seconds(draft.minimum_observation_seconds) }} · 样本
            {{ draft.sample_observation_ms.trim() || '—' }} 毫秒
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">周期</dt>
          <dd>{{ periodicText }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">并发与请求</dt>
          <dd>
            并发 {{ draft.maximum_concurrency.trim() || '—' }} · 每轮
            {{ draft.round_requests.trim() || '—' }} 请求
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">时限</dt>
          <dd>
            整轮 {{ seconds(draft.round_timeout_seconds) }} · 单请求
            {{ seconds(draft.request_timeout_seconds) }}
          </dd>
        </div>
      </dl>
    </section>

    <section class="rounded-lg border bg-card">
      <header class="flex flex-wrap items-start justify-between gap-2 border-b p-3">
        <div class="min-w-0">
          <h3 class="text-sm font-semibold">预算与缓存</h3>
          <p class="text-xs text-muted-foreground">
            预算按保守预留累计；缓存策略只影响缓存稳定性测项的判定。
          </p>
        </div>
        <Button type="button" variant="ghost" size="sm" @click="emit('edit', 'budget')">
          调整预算与缓存
        </Button>
      </header>
      <dl class="grid gap-2 p-3 text-xs sm:grid-cols-2">
        <div>
          <dt class="text-muted-foreground">每线预算</dt>
          <dd>
            {{ amount(draft.line_budget.requests) }} 次 ·
            {{ amount(draft.line_budget.tokens) }} tokens ·
            {{ cost(draft.line_budget.cost_micros_cny) }}
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">计划预算</dt>
          <dd>
            {{ amount(draft.plan_budget.requests) }} 次 ·
            {{ amount(draft.plan_budget.tokens) }} tokens ·
            {{ cost(draft.plan_budget.cost_micros_cny) }}
          </dd>
        </div>
        <div class="sm:col-span-2">
          <dt class="text-muted-foreground">缓存策略</dt>
          <dd>{{ cacheText }}</dd>
        </div>
      </dl>
    </section>
  </div>
</template>
