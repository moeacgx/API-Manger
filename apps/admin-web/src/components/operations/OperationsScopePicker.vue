<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ChevronDown, ListFilter, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import { OperationsApiError, type ScopeChoice } from '@/api/operations'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { ChoicesState } from '@/composables/useOperationsHome'
import { describeOperationsError } from './format'

// 精确范围选择器：每项是已授权目录线路里出现过的（用途键，模型键）；
// 不做别名合并或排名，选择由操作者显式点击，点击前不读取任何首页数据。
// 已有精确范围时收成一行摘要：列表默认不展开，显式点“更换范围”才出现；
// 无范围、尚未选出范围或读取失败时，列表与错误/重试仍直接可见，不藏在折叠里。

const props = defineProps<{ state: ChoicesState; selected: ScopeChoice | null }>()
const emit = defineEmits<{ select: [scope: ScopeChoice]; loadMore: []; refresh: [] }>()

const copy = computed(() => describeOperationsError(props.state.error))
const denied = computed(
  () => props.state.error instanceof OperationsApiError && props.state.error.kind === 'forbidden',
)
const initialLoading = computed(() => props.state.phase === 'loading' && props.state.items.length === 0)
const moreFailed = computed(() => props.state.phase === 'error' && props.state.items.length > 0)
const current = computed(() => props.selected)
/** 只有“已有精确范围 + 列表至少一项 + 不是失败态”才收起；其余情况保持完整选择器可见。 */
const collapsible = computed(
  () => current.value !== null && props.state.items.length > 0 && props.state.phase !== 'error',
)
const expanded = ref(false)

// 收起条件不再成立（重新读取范围、列表清空）时回到收起初态，避免下次带出旧展开状态。
watch(collapsible, (value) => {
  if (!value) expanded.value = false
})

function isSelected(item: ScopeChoice): boolean {
  return (
    props.selected !== null &&
    props.selected.category_key === item.category_key &&
    props.selected.model_key === item.model_key
  )
}

function choose(item: ScopeChoice) {
  expanded.value = false
  emit('select', item)
}
</script>

<template>
  <section class="min-w-0" aria-labelledby="ops-scope-heading" data-testid="ops-scope">
    <!-- 已有精确范围：一行摘要；列表默认收起，只有显式展开才占首屏。 -->
    <button
      v-if="collapsible"
      type="button"
      class="flex min-h-9 w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 rounded-md border border-dashed bg-card px-3 py-1.5 text-left text-[11px] text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
      :aria-expanded="expanded ? 'true' : 'false'"
      aria-controls="ops-scope-list"
      data-testid="ops-scope-summary"
      @click="expanded = !expanded"
    >
      <ListFilter class="size-3.5 shrink-0" aria-hidden="true" />
      <span class="shrink-0">当前范围</span>
      <span class="min-w-0 text-[13px] font-medium break-all text-foreground">{{ current?.model_key }}</span>
      <span class="shrink-0">用途 {{ current?.category_key }}</span>
      <span class="ml-auto shrink-0 font-medium text-foreground">{{ expanded ? '收起' : '更换范围' }}</span>
      <ChevronDown
        class="size-3.5 shrink-0 transition-transform motion-reduce:transition-none"
        :class="expanded ? 'rotate-180' : ''"
        aria-hidden="true"
      />
    </button>

    <div v-else class="flex flex-wrap items-center justify-between gap-2">
      <h2 id="ops-scope-heading" class="flex items-center gap-1.5 text-sm font-semibold">
        <ListFilter class="size-4" aria-hidden="true" />
        用途与模型范围
      </h2>
      <Button variant="outline" size="sm" :disabled="state.phase === 'loading'" @click="emit('refresh')">
        <RefreshCw :class="state.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
        重新读取范围
      </Button>
    </div>
    <h2 v-if="collapsible" id="ops-scope-heading" class="sr-only">用途与模型范围</h2>

    <div v-if="!collapsible || expanded" id="ops-scope-list" class="mt-2 space-y-3">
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

      <template v-else-if="state.items.length > 0">
        <p v-if="moreFailed" class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground" data-testid="ops-scope-more-error">
          <TriangleAlert class="size-4 shrink-0" aria-hidden="true" />
          继续读取更多范围失败：{{ copy.title }}。已读取的范围仍可选择。
          <Button variant="outline" size="sm" @click="state.hasMore ? emit('loadMore') : emit('refresh')">重试</Button>
        </p>

        <ul class="max-h-[26rem] space-y-2 overflow-auto pr-1" aria-label="可选范围">
          <li v-for="item in state.items" :key="item.category_key + '\u0000' + item.model_key">
            <button
              type="button"
              class="flex min-h-11 w-full min-w-0 flex-col items-start rounded-md border bg-card px-3 py-2 text-left transition-colors hover:bg-accent hover:text-accent-foreground"
              :class="isSelected(item) ? 'border-primary bg-accent text-accent-foreground' : ''"
              :aria-pressed="isSelected(item) ? 'true' : 'false'"
              :data-category="item.category_key"
              :data-model="item.model_key"
              @click="choose(item)"
            >
              <span class="w-full text-sm font-medium break-all">{{ item.model_key }}</span>
              <span class="w-full text-xs break-all text-muted-foreground">用途 {{ item.category_key }}</span>
            </button>
          </li>
        </ul>

        <div v-if="state.hasMore" class="space-y-1">
          <Button variant="outline" size="sm" :disabled="state.loadingMore" data-testid="ops-scope-more" @click="emit('loadMore')">
            <LoaderCircle v-if="state.loadingMore" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
            <ChevronDown v-else aria-hidden="true" />
            {{ state.loadingMore ? '读取中…' : '读取更多范围' }}
          </Button>
          <p class="text-xs text-muted-foreground">目录按页读取，不会自动继续。</p>
        </div>
      </template>

      <!-- 收起状态下，重新读取范围是次要动作，放在展开区底部，不占摘要行。 -->
      <div v-if="collapsible" class="flex justify-end">
        <Button variant="outline" size="sm" :disabled="state.phase === 'loading'" @click="emit('refresh')">
          <RefreshCw :class="state.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
          重新读取范围
        </Button>
      </div>
    </div>
  </section>
</template>
