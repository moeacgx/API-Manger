<script setup lang="ts">
import { computed } from 'vue'
import { ShieldAlert } from '@lucide/vue'
import type { QualityJob } from '@/api/quality'
import { Badge } from '@/components/ui/badge'
import {
  describeReason,
  formatBudget,
  formatEpochMs,
  formatInt,
  jobStatusCopy,
  sourceCopy,
} from '@/lib/quality-format'

// 单线路回执详情：状态、原因、栅栏、预留与冻结快照。
// 快照只展示绑定与版本；不展示实例/凭据内部 ID，也没有 URL 或密钥。

const props = defineProps<{
  job: QualityJob
  rounds: number | null
  lineName?: string | null
}>()

const status = computed(() => jobStatusCopy(props.job.status))
const reason = computed(() => describeReason(props.job.reason))
const source = computed(() =>
  props.job.snapshot ? sourceCopy(props.job.snapshot.source) : null,
)

const roundText = computed(() => {
  const job = props.job
  if (props.rounds === null) return `第 ${job.round} 轮`
  if (job.round > props.rounds) return `已执行完全部 ${props.rounds} 轮`
  return `第 ${job.round} / ${props.rounds} 轮`
})

const snapshot = computed(() => props.job.snapshot)
</script>

<template>
  <div class="grid gap-3 text-sm" data-testid="job-detail">
    <dl class="grid gap-2 sm:grid-cols-2">
      <div>
        <dt class="text-xs font-medium text-muted-foreground">线路</dt>
        <dd class="break-all">
          {{ lineName || job.snapshot?.binding.request_model || job.line_id }}
          <span class="block font-mono text-xs text-muted-foreground">{{ job.line_id }}</span>
        </dd>
      </div>
      <div>
        <dt class="text-xs font-medium text-muted-foreground">状态</dt>
        <dd>
          <Badge :variant="status.tone">
            <component :is="status.icon" aria-hidden="true" />
            {{ status.text }}
          </Badge>
        </dd>
      </div>
      <div>
        <dt class="text-xs font-medium text-muted-foreground">原因</dt>
        <dd>
          <p class="font-medium">{{ reason.title }}</p>
          <p class="mt-0.5 text-xs text-muted-foreground">{{ reason.detail }}</p>
          <p class="mt-0.5 font-mono text-xs text-muted-foreground">{{ job.reason }}</p>
        </dd>
      </div>
      <div>
        <dt class="text-xs font-medium text-muted-foreground">轮次</dt>
        <dd class="tabular-nums">{{ roundText }}</dd>
        <dt class="mt-2 text-xs font-medium text-muted-foreground">栅栏</dt>
        <dd class="font-mono tabular-nums">{{ job.fence }}</dd>
      </div>
      <div class="sm:col-span-2">
        <dt class="text-xs font-medium text-muted-foreground">本线路已预留</dt>
        <dd class="tabular-nums">
          {{ formatBudget(job.reserved) }}
          <span class="block text-xs text-muted-foreground">
            保守占用上界；不按不完整用量降额，也不承诺退款。
          </span>
        </dd>
      </div>
    </dl>

    <div v-if="snapshot" class="rounded-md border bg-muted/30 p-3">
      <div class="flex flex-wrap items-center gap-2">
        <span class="text-xs font-medium text-muted-foreground">冻结快照</span>
        <Badge v-if="source" :variant="source.tone" class="px-2 py-0 text-xs">
          <component :is="source.icon" aria-hidden="true" />
          {{ source.text }}
        </Badge>
      </div>
      <dl class="mt-2 grid gap-1 text-xs sm:grid-cols-2">
        <div>
          <dt class="text-muted-foreground">请求模型</dt>
          <dd class="font-mono break-all">{{ snapshot.binding.request_model }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">期望标准模型</dt>
          <dd class="font-mono break-all">{{ snapshot.binding.expected_model }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">映射版本</dt>
          <dd class="font-mono">{{ snapshot.binding.mapping_version }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">登记版本</dt>
          <dd class="tabular-nums">
            {{ snapshot.registration_version }} · 目录线路 {{ snapshot.line_version }} ·
            分类 {{ snapshot.classification_version }}
          </dd>
        </div>
        <div>
          <dt class="text-muted-foreground">授权</dt>
          <dd>{{ snapshot.authorized ? '已授权' : '未授权' }}</dd>
        </div>
        <div>
          <dt class="text-muted-foreground">快照到期</dt>
          <dd>{{ formatEpochMs(Date.parse(snapshot.expires_at) || null) }}</dd>
        </div>
        <div class="sm:col-span-2">
          <dt class="text-muted-foreground">计费与令牌上界</dt>
          <dd class="tabular-nums">
            {{ formatInt(snapshot.request_token_ceiling) }} tokens ·
            {{ formatInt(snapshot.request_cost_micros_cny) }} 微元 · 口径
            <span class="font-mono">{{ snapshot.billing_version }}</span>
          </dd>
        </div>
      </dl>
      <p
        v-if="snapshot.source !== 'authorized_trial'"
        class="mt-2 flex items-start gap-1.5 text-xs text-warning"
      >
        <ShieldAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
        这个快照不是正式授权实测来源；它不会产生可入库的候选。
      </p>
    </div>
    <p v-else class="rounded-md border border-dashed p-3 text-xs text-muted-foreground">
      没有冻结快照：线路未登记为受信目标，或任务在登记前就被阻断。界面不能代替登记。
    </p>
  </div>
</template>
