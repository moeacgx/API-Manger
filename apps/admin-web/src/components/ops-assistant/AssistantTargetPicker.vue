<script setup lang="ts">
import { computed } from 'vue'
import { ChevronDown, ListFilter, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import { ConsultationApiError, type TargetChoice } from '@/api/consultation-contract'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { TargetsState } from '@/composables/useConsultation'
import { describeConsultationError } from './format'

// 获准目标选择器：目标来自服务端可见目录登记，标签固定为“目录试测登记”，不按相似名称合并。
// 游标只取本页最后一个可见项，由服务端返回、原样回传；不预取，选择后才可提问。

const props = defineProps<{ state: TargetsState; selected: TargetChoice | null }>()
const emit = defineEmits<{ select: [target: TargetChoice]; loadMore: []; refresh: [] }>()

const copy = computed(() => describeConsultationError(props.state.error))
const denied = computed(
  () => props.state.error instanceof ConsultationApiError && props.state.error.kind === 'forbidden',
)
const initialLoading = computed(
  () => props.state.phase === 'loading' && !props.state.loadingMore && props.state.items.length === 0,
)

function isSelected(item: TargetChoice): boolean {
  return (
    props.selected !== null &&
    props.selected.selector === item.selector &&
    props.selected.businessVersion === item.businessVersion
  )
}
</script>

<template>
  <section class="min-w-0 space-y-3" aria-labelledby="assistant-targets-heading" data-testid="assistant-targets">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 id="assistant-targets-heading" class="flex items-center gap-1.5 text-sm font-semibold">
        <ListFilter class="size-4" aria-hidden="true" />
        获准目标
      </h2>
      <Button variant="outline" size="sm" :disabled="state.phase === 'loading'" @click="emit('refresh')">
        <RefreshCw :class="state.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
        重新读取目标
      </Button>
    </div>

    <p class="text-xs leading-relaxed text-muted-foreground">
      只列出当前账号获准查看的已登记目标；选择器不是权限，每次提问都会重新校验会话与来源许可。
    </p>

    <p v-if="initialLoading" role="status" class="flex items-center gap-2 text-sm text-muted-foreground">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取获准目标…
    </p>

    <Alert v-else-if="state.phase === 'error'" :variant="denied ? 'destructive' : 'warning'" data-testid="assistant-targets-error">
      <ShieldAlert v-if="denied" class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ copy.title }}</AlertTitle>
        <AlertDescription>{{ copy.detail }}</AlertDescription>
        <div v-if="denied || copy.retryable" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('refresh')">{{ denied ? '重新读取目标' : '重试' }}</Button>
        </div>
      </div>
    </Alert>

    <p v-else-if="state.phase === 'ready' && state.items.length === 0" class="rounded-md border border-dashed p-3 text-sm" data-testid="assistant-targets-empty">
      当前账号没有获准的目录试测登记；这不代表没有记录，也不代表没有风险。
    </p>

    <ul v-else-if="state.items.length > 0" class="max-h-[26rem] space-y-2 overflow-auto pr-1" aria-label="获准目标">
      <li v-for="item in state.items" :key="item.selector">
        <button
          type="button"
          class="flex min-h-11 w-full min-w-0 flex-col items-start rounded-md border bg-card px-3 py-2 text-left transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          :class="isSelected(item) ? 'border-primary bg-accent text-accent-foreground' : ''"
          :aria-pressed="isSelected(item) ? 'true' : 'false'"
          :data-selector="item.selector"
          @click="emit('select', item)"
        >
          <span class="w-full text-sm font-medium">目录试测登记</span>
          <span class="w-full font-mono text-xs break-all text-muted-foreground">{{ item.selector }}</span>
          <span class="w-full text-xs text-muted-foreground">业务版本 {{ item.businessVersion }}</span>
        </button>
      </li>
    </ul>

    <div v-if="state.next !== null && state.items.length > 0" class="space-y-1">
      <Button variant="outline" size="sm" :disabled="state.loadingMore" data-testid="assistant-targets-more" @click="emit('loadMore')">
        <LoaderCircle v-if="state.loadingMore" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <ChevronDown v-else aria-hidden="true" />
        {{ state.loadingMore ? '读取中…' : '读取更多目标' }}
      </Button>
      <p class="text-xs text-muted-foreground">按页读取，不会自动继续。</p>
    </div>
  </section>
</template>
