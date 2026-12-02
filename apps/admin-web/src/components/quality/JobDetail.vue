<script setup lang="ts">
import { computed } from 'vue'
import { ShieldAlert } from '@lucide/vue'
import type { QualityJob } from '@/api/quality'
import { Badge } from '@/components/ui/badge'
import { formatTimestamp } from '@/lib/catalog-format'
import { describeReason, formatBudget, jobStatusCopy, sourceCopy } from '@/lib/quality-format'

// 单线路回执详情：状态、原因、栅栏、预留与冻结快照。
// 快照只有 binding/source/registration_version/expires_at 四个公开字段。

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
        <span class="text-xs font-medium text-muted-foreground">任务快照</span>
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
          <dd class="tabular-nums">登记版本 {{ snapshot.registration_version }}</dd>
        </div>
        <div class="sm:col-span-2">
          <dt class="text-muted-foreground">快照到期</dt>
          <dd>{{ formatTimestamp(snapshot.expires_at) }}</dd>
        </div>
      </dl>
      <p class="mt-2 text-xs text-muted-foreground">
        这是创建任务时登记的来源与绑定，只说明数据从哪里来；回执不含授权、凭据或计费口径，
        当前是否仍有权限由服务端在每次执行和候选重验时判定。
      </p>
      <p
        v-if="snapshot.source !== 'authorized_trial'"
        class="mt-2 flex items-start gap-1.5 text-xs text-warning"
      >
        <ShieldAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
        这个快照不是正式授权实测来源；它不会产生可入库的候选。
      </p>
    </div>
    <p v-else class="rounded-md border border-dashed p-3 text-xs text-muted-foreground">
      回执里没有快照：按上方服务端给出的状态与原因理解（例如目标未登记、登记范围已变化，或任务在登记前被阻断），
      界面不据此推断具体原因。
    </p>
  </div>
</template>
