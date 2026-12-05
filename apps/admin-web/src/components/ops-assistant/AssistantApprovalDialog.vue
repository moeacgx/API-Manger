<script setup lang="ts">
import { computed } from 'vue'
import { LoaderCircle, ShieldCheck } from '@lucide/vue'
import type { Run } from '@/api/ops-agent-contract'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { formatInstant, jobMatchCopy } from './agent-format'

// 管理员审批对话框：只展示当前这一条运行及其同一单项范围；
// 只有点击“批准”或“驳回”才会发写请求。取消、Esc 与遮罩关闭都不产生写入。

const props = defineProps<{ open: boolean; run: Run | null; pending: boolean }>()
const emit = defineEmits<{ 'update:open': [open: boolean]; approve: []; reject: [] }>()

const job = computed(() => props.run?.job ?? null)
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent data-testid="agent-approval-dialog">
      <div class="border-b px-5 py-4">
        <DialogTitle>管理员审批 · 单项任务</DialogTitle>
        <DialogDescription class="mt-1 text-sm text-muted-foreground">
          批准范围仅限下面这一条已有待确认任务；不会顺带处理其他任务或改变咨询权限。
        </DialogDescription>
      </div>

      <div v-if="run && job" class="grid min-w-0 gap-4 px-5 py-4">
        <dl class="grid gap-2 text-sm sm:grid-cols-[7rem_minmax(0,1fr)]">
          <dt class="text-muted-foreground">对象</dt>
          <dd class="font-medium break-all">{{ job.modelKey }}</dd>
          <dt class="text-muted-foreground">规则与方案</dt>
          <dd class="break-all">{{ job.ruleId }} · v{{ job.ruleVersion }} · 方案 v{{ job.planVersion }}</dd>
          <dt class="text-muted-foreground">目标实例 / 组</dt>
          <dd class="break-all">{{ job.targetInstance }} / {{ job.targetGroup }}</dd>
          <dt class="text-muted-foreground">确认标签</dt>
          <dd class="flex flex-wrap gap-1.5">
            <span v-if="job.confirmedTags.length === 0" class="text-muted-foreground">未报告确认标签</span>
            <span
              v-for="tag in job.confirmedTags"
              :key="tag"
              class="rounded-md border bg-muted px-2 py-0.5 text-xs"
            >{{ tag }}</span>
          </dd>
          <dt class="text-muted-foreground">预览有效期</dt>
          <dd>
            <time :datetime="run.expiresAt">{{ formatInstant(run.expiresAt) }}</time>
            <span class="block text-xs text-muted-foreground">服务端时间；到期后不能提交或批准。</span>
          </dd>
          <dt class="text-muted-foreground">运行版本</dt>
          <dd>r{{ run.revision }} · {{ run.id }}</dd>
        </dl>

        <p class="rounded-md border bg-muted/40 p-3 text-xs leading-relaxed text-muted-foreground">
          {{ jobMatchCopy(job) }}
        </p>

        <Alert variant="warning">
          <ShieldCheck class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid min-w-0 gap-1">
            <AlertTitle>批准后的模拟队列效果</AlertTitle>
            <AlertDescription>
              批准会在服务端原审批下创建本次运行对应的<strong>模拟绑定队列任务</strong>，状态显示为「已批准 · 待模拟绑定」。
              这不代表已分配、已同步或已执行，也不会直接改写规则、标签、目录组或通道。
            </AlertDescription>
          </div>
        </Alert>
      </div>

      <div class="flex flex-wrap justify-end gap-2 border-t px-5 py-4">
        <Button type="button" variant="outline" :disabled="pending" @click="emit('update:open', false)">取消</Button>
        <Button type="button" variant="outline" :disabled="pending" data-testid="agent-reject" @click="emit('reject')">
          <LoaderCircle v-if="pending" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          驳回
        </Button>
        <Button type="button" :disabled="pending" data-testid="agent-approve" @click="emit('approve')">
          <LoaderCircle v-if="pending" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          批准并排队
        </Button>
      </div>
    </DialogContent>
  </Dialog>
</template>
