<script setup lang="ts">
import { computed } from 'vue'
import { BadgeCheck, LoaderCircle, ShieldAlert, TriangleAlert, X } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import type { CandidateState } from '@/composables/useQuality'
import { describeQualityError, isQualityRetryable } from '@/lib/quality-error'
import { candidateCopy, candidateDetail } from '@/lib/quality-format'

// 候选是单线路的只读重验结果：
// - 只有服务端实际返回 pending_confirmation 才显示“待确认”。
// - 绝不提供同步按钮；界面勾选或一条线路成功都不会让兄弟模型晋级。

const props = defineProps<{
  state: CandidateState
  lineName?: string | null
}>()

const emit = defineEmits<{
  close: []
  retry: [jobId: string]
}>()

const statusCopy = computed(() =>
  props.state.result ? candidateCopy(props.state.result.status) : null,
)
const detail = computed(() => {
  const result = props.state.result
  return result ? candidateDetail(result.status) : ''
})
const pending = computed(
  () => props.state.result?.status === 'pending_confirmation' && props.state.result.candidate,
)
const proof = computed(() => props.state.result?.candidate ?? null)

function errorCopy() {
  return describeQualityError(props.state.error)
}

function onOpenChange(open: boolean) {
  if (!open) emit('close')
}
</script>

<template>
  <Dialog :open="state.phase !== 'idle'" @update:open="onOpenChange">
    <DialogContent>
      <header class="flex shrink-0 items-start justify-between gap-4 border-b p-4">
        <div class="min-w-0">
          <DialogTitle>线路候选</DialogTitle>
          <DialogDescription class="mt-1">
            服务端此刻重新核对授权、版本与证据；这里只读，不批准、不同步。
          </DialogDescription>
        </div>
        <DialogClose as-child>
          <Button variant="ghost" size="sm">
            <X aria-hidden="true" />
            <span class="sr-only">关闭候选详情</span>
          </Button>
        </DialogClose>
      </header>

      <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
        <div
          v-if="state.phase === 'loading'"
          role="status"
          class="flex items-center gap-2 text-sm text-muted-foreground"
        >
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在重新核对候选…
        </div>

        <Alert v-else-if="state.phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ errorCopy().title }}</AlertTitle>
            <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
            <div v-if="state.jobId && isQualityRetryable(state.error)" class="mt-2">
              <Button variant="outline" size="sm" @click="emit('retry', state.jobId)">重试</Button>
            </div>
          </div>
        </Alert>

        <template v-else-if="state.result">
          <div class="flex flex-wrap items-center gap-2">
            <Badge v-if="statusCopy" :variant="statusCopy.tone">
              <component :is="statusCopy.icon" aria-hidden="true" />
              {{ statusCopy.text }}
            </Badge>
            <span v-if="lineName" class="text-sm">{{ lineName }}</span>
          </div>

          <p class="text-sm">{{ detail }}</p>

          <div v-if="pending && proof" class="rounded-lg border bg-muted/30 p-4">
            <p class="flex items-center gap-2 text-sm font-medium">
              <BadgeCheck class="size-4 text-success" aria-hidden="true" />
              单线路候选证明
            </p>
            <dl class="mt-2 grid gap-1 text-xs sm:grid-cols-2">
              <div>
                <dt class="text-muted-foreground">规则版本</dt>
                <dd class="font-mono">{{ proof.rule_version }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">方案版本</dt>
                <dd class="tabular-nums">{{ proof.plan_key }} · v{{ proof.plan_version }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">线路</dt>
                <dd class="font-mono break-all">{{ proof.line_id }}</dd>
              </div>
              <div>
                <dt class="text-muted-foreground">自动同步</dt>
                <dd>否（服务端恒为 false）</dd>
              </div>
              <div class="sm:col-span-2">
                <dt class="text-muted-foreground">证据 ID</dt>
                <dd class="font-mono break-all">
                  {{ proof.evidence_ids.join(', ') || '未返回证据 ID' }}
                </dd>
              </div>
            </dl>
            <p class="mt-3 text-xs text-muted-foreground">
              这只是一条线路在当前证据下的待确认候选。同组其它模型、同站点其它分组都不会因此晋级；
              正式审批与自动同步授权接线尚未在本片实现。
            </p>
          </div>

          <Alert v-else-if="!pending" variant="warning">
            <ShieldAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
            <AlertDescription>
              服务端没有返回候选证明。界面不会把部分成功、夹具通过或人工勾选当成候选。
            </AlertDescription>
          </Alert>

          <p class="text-xs text-muted-foreground">
            候选会随授权、版本或证据变化失效；审批方必须在自己的事务里按这些版本重新核对。
          </p>
        </template>
      </div>
    </DialogContent>
  </Dialog>
</template>
