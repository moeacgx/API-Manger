<script setup lang="ts">
import { usePersonal } from '@/composables/usePersonal'
import { computed } from 'vue'
import { ChevronDown, ChevronRight, Database, LoaderCircle, RefreshCw, Server, TriangleAlert } from '@lucide/vue'
import type { TrafficTarget, TrafficTargetCursor } from '@/api/traffic'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import type { TrafficLoadPhase } from '@/composables/useTrafficHistory'
import {
  describeTrafficError,
  isRejectedTrafficError,
  isRetryableTrafficError,
} from './format'

// 可选目标只来自服务端返回的已授权登记。相同实例/分组/模型的登记会带上实例号与
// 稳定键片段，避免把标签相同的两个范围混成一个；不接受手工输入目标。
const props = defineProps<{
  phase: TrafficLoadPhase
  items: TrafficTarget[]
  next: TrafficTargetCursor | null
  error: unknown
  loadingMore: boolean
  moreError: unknown
  selected: string | null
}>()

const emit = defineEmits<{
  select: [target: string]
  more: []
  refresh: []
}>()

const copy = computed(() => describeTrafficError(props.error))
const canRetry = computed(() => isRetryableTrafficError(props.error))
// 422 拒绝的位置不能靠同一游标重试：只提供不带旧游标的第一页重新读取。
const rejected = computed(() => isRejectedTrafficError(props.error))
const moreCopy = computed(() => describeTrafficError(props.moreError))

/** 同标签的目标数量：只有标签重复时才需要额外上下文。 */
const labelCounts = computed(() => {
  const counts = new Map<string, number>()
  for (const item of props.items) {
    const key = `${item.instance.label}\u0000${item.group}\u0000${item.requested_model}`
    counts.set(key, (counts.get(key) ?? 0) + 1)
  }
  return counts
})

function repeats(item: TrafficTarget): boolean {
  const key = `${item.instance.label}\u0000${item.group}\u0000${item.requested_model}`
  return (labelCounts.value.get(key) ?? 0) > 1
}

function shortKey(target: string): string {
  return target.length > 10 ? `${target.slice(0, 10)}…` : target
}
const personal = usePersonal()
</script>

<template>
  <section aria-labelledby="traffic-targets-heading" class="space-y-3">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
      <h2 id="traffic-targets-heading" class="flex items-center gap-2 text-base font-semibold">
        <Database class="size-4 text-muted-foreground" aria-hidden="true" />
        已授权目标
      </h2>
      <Button
        variant="outline"
        size="sm"
        :disabled="phase === 'loading'"
        :aria-busy="phase === 'loading' ? 'true' : 'false'"
        @click="emit('refresh')"
      >
        <LoaderCircle v-if="phase === 'loading'" class="animate-spin" aria-hidden="true" />
        <RefreshCw v-else aria-hidden="true" />
        重新读取目标
      </Button>
    </div>

    <div class="flex items-center gap-1 text-sm text-muted-foreground">
      <span>选择目标后才读取它的历史</span>
      <HelpTip label="授权目标口径">
        这里只列出服务端已登记并授权读取的目标。选择一个目标才会读取它的历史；不会自动轮询或预取。
      </HelpTip>
    </div>

    <p v-if="phase === 'loading' && items.length === 0" class="text-sm text-muted-foreground" role="status">
      正在读取授权目标…
    </p>

    <Alert v-else-if="phase === 'error'" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="space-y-2">
        <p class="font-medium">{{ copy.title }}</p>
        <AlertDescription>{{ copy.detail }}</AlertDescription>
        <Button
          v-if="canRetry || rejected"
          variant="outline"
          size="sm"
          :data-action="rejected ? 'reread-targets' : undefined"
          @click="emit('refresh')"
        >
          <RefreshCw aria-hidden="true" />
          {{ rejected ? '重新读取目标' : '重试' }}
        </Button>
      </div>
    </Alert>

    <div
      v-else-if="phase === 'ready' && items.length === 0"
      class="rounded-md border border-dashed px-4 py-6 text-sm"
      data-state="no-targets"
    >
      <p class="font-medium">没有可读取的目标</p>
      <p class="mt-1 text-muted-foreground">
        <template v-if="personal">暂无可用的流量目标。站点开始采集流量后再查看。</template>
        <template v-else>当前会话的实例读取授权下没有已登记、已启用的流量目标。请联系管理员完成实例授权与目标登记后再试。</template>
      </p>
    </div>

    <!-- Demo 式紧凑目标卡：全宽、横向可浏览；只展示授权列表里真实存在的实例/分组/模型，缺失值写“待观测”。 -->
    <ul
      v-else-if="items.length > 0"
      class="flex snap-x gap-2 overflow-x-auto pb-2"
      aria-label="可选流量目标"
      data-testid="traffic-target-strip"
    >
      <li v-for="item in items" :key="item.target" class="w-64 shrink-0 snap-start sm:w-72">
        <button
          type="button"
          class="flex h-full min-h-11 w-full items-start gap-2 rounded-lg border bg-card px-3 py-2 text-left transition-colors hover:bg-accent hover:text-accent-foreground"
          :class="selected === item.target ? 'border-primary bg-accent text-accent-foreground' : ''"
          :aria-pressed="selected === item.target ? 'true' : 'false'"
          :data-target="item.target"
          @click="emit('select', item.target)"
        >
          <component
            :is="selected === item.target ? ChevronDown : ChevronRight"
            class="mt-0.5 size-4 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <span class="min-w-0 flex-1 space-y-0.5">
            <span class="flex items-center gap-1.5 text-sm font-medium">
              <Server class="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
              <span class="truncate">{{ item.instance.label || '待观测' }}</span>
              <span class="shrink-0 text-xs font-normal text-muted-foreground">#{{ item.instance.id || '待观测' }}</span>
            </span>
            <span class="block truncate text-xs text-muted-foreground">分组 {{ item.group || '待观测' }}</span>
            <span class="block truncate text-xs text-muted-foreground">请求模型 {{ item.requested_model || '待观测' }}</span>
            <span v-if="repeats(item)" class="block truncate text-xs text-muted-foreground">
              同名范围，稳定键 {{ shortKey(item.target) }}
            </span>
          </span>
        </button>
      </li>
    </ul>

    <div v-if="next !== null && phase === 'ready'" class="space-y-2">
      <Button
        variant="outline"
        size="sm"
        data-action="load-more-targets"
        :disabled="loadingMore"
        @click="emit('more')"
      >
        <LoaderCircle v-if="loadingMore" class="animate-spin" aria-hidden="true" />
        <ChevronDown v-else aria-hidden="true" />
        {{ loadingMore ? '正在读取更多目标…' : '读取更多目标' }}
      </Button>
      <p class="text-xs text-muted-foreground">
        目标列表按服务端游标分页；这里不会自动继续，也不会预先读取任何目标的历史。
      </p>
    </div>

    <Alert v-if="moreError" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="space-y-1">
        <p class="font-medium">{{ moreCopy.title }}</p>
        <AlertDescription>{{ moreCopy.detail }}</AlertDescription>
      </div>
    </Alert>
  </section>
</template>
