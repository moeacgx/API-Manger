<script setup lang="ts">
import { computed } from 'vue'
import { LoaderCircle, Pause, RefreshCw, TriangleAlert, X } from '@lucide/vue'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { ExecutionView } from '@/composables/useIntake'
import {
  executionOutcomeCopy,
  executionStatusCopy,
  formatTimestamp,
  reasonList,
} from '@/lib/intake-format'
import { describeIntakeError } from '@/lib/intake-error'

// 执行进度：入队只创建执行，逐线路结论异步写入。
// completed 只表示已遍历创建时的范围，绝不能说成“全部通过”。
const props = defineProps<{ view: ExecutionView }>()

const emit = defineEmits<{
  retry: []
  pause: []
  resume: []
  close: []
  page: [page: number]
}>()

const exec = computed(() => props.view.execution)
const items = computed(() => props.view.items)

function errorCopy() {
  return describeIntakeError(items.value.error)
}
</script>

<template>
  <section aria-labelledby="execution-title" class="rounded-lg border bg-card p-4">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div class="min-w-0">
        <h3
          id="execution-title"
          tabindex="-1"
          class="flex flex-wrap items-center gap-2 text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        >
          规则执行
          <Badge :variant="executionStatusCopy(exec.status).tone">
            {{ executionStatusCopy(exec.status).text }}
          </Badge>
          <Badge v-if="view.replayed" variant="warning">同键重放</Badge>
          <Badge v-if="!view.polling && (exec.status === 'queued' || exec.status === 'running')" variant="neutral">
            已暂停刷新
          </Badge>
        </h3>
        <p class="mt-0.5 text-xs text-muted-foreground">
          规则 v{{ exec.rule_version }} · 第 {{ exec.attempts }} 次尝试 ·
          更新于 {{ formatTimestamp(exec.updated_at) }}
        </p>
      </div>
      <div class="flex flex-wrap gap-2">
        <Button v-if="view.polling" variant="outline" size="sm" @click="emit('pause')">
          <Pause aria-hidden="true" />
          停止刷新
        </Button>
        <Button
          v-else-if="exec.status === 'queued' || exec.status === 'running'"
          variant="outline"
          size="sm"
          @click="emit('resume')"
        >
          <RefreshCw aria-hidden="true" />
          恢复刷新
        </Button>
        <Button variant="ghost" size="sm" aria-label="关闭执行进度" @click="emit('close')">
          <X aria-hidden="true" />
        </Button>
      </div>
    </div>

    <dl class="mt-3 grid grid-cols-2 gap-2 text-sm sm:grid-cols-5">
      <div class="rounded-md border p-2">
        <dt class="text-xs text-muted-foreground">已处理 / 总数</dt>
        <dd class="font-semibold tabular-nums">{{ exec.processed }} / {{ exec.total }}</dd>
      </div>
      <div class="rounded-md border p-2">
        <dt class="text-xs text-muted-foreground">新建任务</dt>
        <dd class="font-semibold tabular-nums">{{ exec.created }}</dd>
      </div>
      <div class="rounded-md border p-2">
        <dt class="text-xs text-muted-foreground">沿用任务</dt>
        <dd class="font-semibold tabular-nums">{{ exec.reused }}</dd>
      </div>
      <div class="rounded-md border p-2">
        <dt class="text-xs text-muted-foreground">排除</dt>
        <dd class="font-semibold tabular-nums">{{ exec.excluded }}</dd>
      </div>
      <div class="rounded-md border p-2">
        <dt class="text-xs text-muted-foreground">原因</dt>
        <dd class="text-xs">{{ exec.reasons.length ? reasonList(exec.reasons) : '无' }}</dd>
      </div>
    </dl>

    <p
      v-if="exec.status === 'completed'"
      class="mt-2 text-xs text-muted-foreground"
    >
      执行完成表示已遍历创建时的目录范围；是否通过仍要看每条任务的状态，达标也只是待管理员确认。
    </p>
    <p v-if="exec.status === 'blocked'" class="mt-2 text-xs text-warning">
      执行已阻止，已提交结果与未完成进度保留；规则调整后请用新的请求键发起执行。
    </p>
    <p v-if="view.failures > 0" class="mt-2 flex items-center gap-1 text-xs text-warning">
      <LoaderCircle
        v-if="view.polling"
        class="size-3.5 animate-spin motion-reduce:animate-none"
        aria-hidden="true"
      />
      <TriangleAlert v-else class="size-3.5" aria-hidden="true" />
      第 {{ view.failures }} 次刷新失败{{ view.polling ? '，正在重试' : '，刷新已暂停' }}。
    </p>

    <div
      v-if="items.phase === 'loading' && items.items.length === 0"
      role="status"
      class="mt-3 flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在载入逐线路结论…
    </div>

    <div v-else-if="items.phase === 'error'" class="mt-3">
      <p class="flex items-start gap-1.5 text-sm text-danger">
        <TriangleAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
        {{ errorCopy().title }}：{{ errorCopy().detail }}
      </p>
      <Button variant="outline" size="sm" class="mt-2" @click="emit('retry')">重试</Button>
    </div>

    <div
      v-else-if="items.items.length === 0"
      class="mt-3 rounded-md border border-dashed p-4 text-sm text-muted-foreground"
    >
      还没有逐线路结论。执行仍在处理，或范围内没有可判定线路。
    </div>

    <div v-else class="mt-3 overflow-x-auto rounded-md border">
      <table class="w-full min-w-[34rem] border-collapse text-sm">
        <caption class="sr-only">逐线路执行结论；excluded 的行没有任务 ID。</caption>
        <thead class="bg-muted/60 text-left text-xs text-muted-foreground">
          <tr>
            <th scope="col" class="px-3 py-2 font-medium">线路</th>
            <th scope="col" class="px-3 py-2 font-medium">结论</th>
            <th scope="col" class="px-3 py-2 font-medium">任务</th>
            <th scope="col" class="px-3 py-2 font-medium">原因</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="item in items.items" :key="item.line_id" class="border-t align-top">
            <td class="px-3 py-2 font-mono text-xs break-all">{{ item.line_id }}</td>
            <td class="px-3 py-2">
              <Badge :variant="executionOutcomeCopy(item.outcome).tone">
                {{ executionOutcomeCopy(item.outcome).text }}
              </Badge>
            </td>
            <td class="px-3 py-2 font-mono text-xs break-all">
              {{ item.job_id ?? '—' }}
            </td>
            <td class="px-3 py-2 text-xs">
              <span v-if="item.reasons.length">{{ reasonList(item.reasons) }}</span>
              <span v-if="item.conflicts.length" class="block text-warning">
                冲突：{{ item.conflicts.join('、') }}
              </span>
              <span v-if="!item.reasons.length && !item.conflicts.length" class="text-muted-foreground">—</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <nav
      v-if="items.phase === 'ready' && items.total > items.limit"
      class="mt-2 flex flex-wrap items-center justify-between gap-2 text-xs"
      aria-label="逐线路结论分页"
    >
      <p class="text-muted-foreground">已处理 {{ items.total }} 条，第 {{ items.page }} 页</p>
      <div class="flex gap-2">
        <Button variant="outline" size="sm" :disabled="items.page <= 1" @click="emit('page', items.page - 1)">
          上一页
        </Button>
        <Button
          variant="outline"
          size="sm"
          :disabled="items.page * items.limit >= items.total"
          @click="emit('page', items.page + 1)"
        >
          下一页
        </Button>
      </div>
    </nav>
  </section>
</template>
