<script setup lang="ts">
import { computed } from 'vue'
import { ChevronDown, ListFilter, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import { OperationsApiError, type ScopeChoice } from '@/api/operations'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { ChoicesState } from '@/composables/useOperationsHome'
import { describeOperationsError } from './format'

// 精确范围选择器：每项是已授权目录线路里出现过的（用途键，模型键）；
// 不做别名合并或排名，选择由操作者显式点击，点击前不读取任何首页数据。

const props = defineProps<{ state: ChoicesState; selected: ScopeChoice | null }>()
const emit = defineEmits<{ select: [scope: ScopeChoice]; loadMore: []; refresh: [] }>()

const copy = computed(() => describeOperationsError(props.state.error))
const denied = computed(
  () => props.state.error instanceof OperationsApiError && props.state.error.kind === 'forbidden',
)
const initialLoading = computed(() => props.state.phase === 'loading' && props.state.items.length === 0)

function isSelected(item: ScopeChoice): boolean {
  return (
    props.selected !== null &&
    props.selected.category_key === item.category_key &&
    props.selected.model_key === item.model_key
  )
}
</script>

<template>
  <section class="min-w-0 space-y-3" aria-labelledby="ops-scope-heading" data-testid="ops-scope">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 id="ops-scope-heading" class="flex items-center gap-1.5 text-sm font-semibold">
        <ListFilter class="size-4" aria-hidden="true" />
        用途与模型范围
      </h2>
      <Button variant="outline" size="sm" :disabled="state.phase === 'loading'" @click="emit('refresh')">
        <RefreshCw :class="state.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
        重新读取范围
      </Button>
    </div>

    <p class="text-xs leading-relaxed text-muted-foreground">
      范围来自当前账号可读的目录线路，每项是精确的用途键与模型键，不合并别名、不排名。
      选择一项才会读取它的运营数据，不会预取。
    </p>

    <p v-if="initialLoading" role="status" class="flex items-center gap-2 text-sm text-muted-foreground">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取可选范围…
    </p>

    <Alert v-else-if="state.phase === 'error' && state.items.length === 0" :variant="denied ? 'destructive' : 'warning'" data-testid="ops-scope-error">
      <ShieldAlert v-if="denied" class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <AlertTitle>{{ copy.title }}</AlertTitle>
        <AlertDescription>{{ copy.detail }}</AlertDescription>
        <div v-if="denied || copy.retryable" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('refresh')">{{ denied ? '重新读取范围' : '重试' }}</Button>
        </div>
      </div>
    </Alert>

    <p v-else-if="state.phase === 'ready' && state.items.length === 0" class="rounded-md border border-dashed p-3 text-sm" data-testid="ops-scope-empty">
      <span v-if="state.hasMore">当前页没有可选范围，但目录仍有后续页，可以继续查找。</span>
      <span v-else>目录里没有已分类的线路，因此没有可选范围；这不代表没有待办或没有报价。</span>
    </p>

    <ul v-else-if="state.items.length > 0" class="max-h-[26rem] space-y-2 overflow-auto pr-1" aria-label="可选范围">
      <li v-for="item in state.items" :key="item.category_key + '\u0000' + item.model_key">
        <button
          type="button"
          class="flex min-h-11 w-full min-w-0 flex-col items-start rounded-md border bg-card px-3 py-2 text-left transition-colors hover:bg-accent hover:text-accent-foreground"
          :class="isSelected(item) ? 'border-primary bg-accent text-accent-foreground' : ''"
          :aria-pressed="isSelected(item) ? 'true' : 'false'"
          :data-category="item.category_key"
          :data-model="item.model_key"
          @click="emit('select', item)"
        >
          <span class="w-full text-sm font-medium break-all">{{ item.model_key }}</span>
          <span class="w-full text-xs break-all text-muted-foreground">用途 {{ item.category_key }}</span>
        </button>
      </li>
    </ul>

    <div v-if="state.hasMore && state.items.length > 0" class="space-y-1">
      <Button variant="outline" size="sm" :disabled="state.loadingMore" data-testid="ops-scope-more" @click="emit('loadMore')">
        <LoaderCircle v-if="state.loadingMore" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <ChevronDown v-else aria-hidden="true" />
        {{ state.loadingMore ? '读取中…' : '读取更多范围' }}
      </Button>
      <p class="text-xs text-muted-foreground">目录按页读取，不会自动继续。</p>
    </div>
  </section>
</template>
