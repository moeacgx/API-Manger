<script setup lang="ts">
import { computed } from 'vue'
import { CircleCheck, LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/vue'
import { READINESS_ENDPOINT } from '@/api/health'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { ReadinessView } from '@/composables/useReadiness'
import { describeUnavailable } from '@/lib/readiness-text'

const props = defineProps<{ view: ReadinessView }>()
const emit = defineEmits<{ retry: [] }>()

const timeFormatter = new Intl.DateTimeFormat('zh-CN', {
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
  hour12: false,
})

const unavailable = computed(() =>
  props.view.phase === 'unavailable'
    ? describeUnavailable(props.view.reason, props.view.httpStatus)
    : null,
)

const checkedAt = computed(() =>
  props.view.phase === 'loading' ? '检查中' : timeFormatter.format(props.view.checkedAt),
)

const httpStatusText = computed(() => {
  if (props.view.phase === 'loading') return '检查中'
  const status = props.view.phase === 'connected' ? 200 : props.view.httpStatus
  return status === undefined ? '未收到响应' : `HTTP ${status}`
})
</script>

<template>
  <section aria-labelledby="readiness-title" :aria-busy="view.phase === 'loading'" class="max-w-2xl">
    <div class="flex flex-wrap items-center justify-between gap-3">
      <h2 id="readiness-title" class="text-lg font-semibold">后端连接</h2>
      <div role="status" aria-live="polite">
        <Badge v-if="view.phase === 'loading'" variant="neutral">
          <LoaderCircle class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          检查中
        </Badge>
        <Badge v-else-if="view.phase === 'connected'" variant="success">
          <CircleCheck aria-hidden="true" />
          已连接
        </Badge>
        <Badge v-else variant="danger">
          <TriangleAlert aria-hidden="true" />
          不可用
        </Badge>
      </div>
    </div>
    <p class="mt-1 text-sm text-muted-foreground">管理端通过同源接口确认后端是否可以提供服务。</p>

    <Alert v-if="unavailable" variant="destructive" class="mt-5">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-3">
        <div class="grid gap-1">
          <AlertTitle>{{ unavailable.title }}</AlertTitle>
          <AlertDescription>{{ unavailable.detail }}</AlertDescription>
        </div>
        <div>
          <Button @click="emit('retry')">
            <RefreshCw aria-hidden="true" />
            重试
          </Button>
        </div>
      </div>
    </Alert>
    <template v-else-if="view.phase === 'connected'">
      <p class="mt-5 text-sm">后端已就绪，可以正常提供服务。</p>
      <div class="mt-4">
        <Button variant="outline" @click="emit('retry')">
          <RefreshCw aria-hidden="true" />
          重新检查
        </Button>
      </div>
    </template>
    <p v-else class="mt-5 text-sm text-muted-foreground">正在检查后端状态…</p>

    <dl class="mt-6 grid grid-cols-[max-content_1fr] gap-x-6 gap-y-2 border-t pt-4 text-sm">
      <dt class="text-muted-foreground">检查接口</dt>
      <dd class="min-w-0 break-all"><code>GET {{ READINESS_ENDPOINT }}</code></dd>
      <dt class="text-muted-foreground">最近检查</dt>
      <dd>{{ checkedAt }}</dd>
      <dt class="text-muted-foreground">响应状态</dt>
      <dd>{{ httpStatusText }}</dd>
    </dl>
  </section>
</template>
