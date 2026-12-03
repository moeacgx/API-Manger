<script setup lang="ts">
import { computed } from 'vue'
import { ChevronDown, Info, ListFilter, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert, X } from '@lucide/vue'
import { FinanceApiError } from '@/api/finance'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import type { FinanceTargetsState } from '@/composables/useFinance'
import { describeFinanceError, formatWindow, unitLabel } from './format'

// 只读目标选择器：目标来自服务端预登记；选择器不是权限。
// 游标是服务端不透明位置，空页也可能仍有后续授权目标；这里只按游标续查，不预取。

const props = withDefaults(
  defineProps<{
    state: FinanceTargetsState
    selected: string[]
    maxSelected?: number
  }>(),
  { maxSelected: 20 },
)

const emit = defineEmits<{
  toggle: [selector: string]
  loadMore: []
  refresh: []
  clear: []
}>()

const initialLoading = computed(
  () => props.state.phase === 'loading' && !props.state.loadingMore && props.state.items.length === 0,
)
const errorCopy = computed(() => describeFinanceError(props.state.error))
const errorVariant = computed<'default' | 'warning' | 'destructive'>(() => {
  const kind = props.state.error instanceof FinanceApiError ? props.state.error.kind : 'failed'
  return kind === 'forbidden' || kind === 'unauthorized' ? 'destructive' : 'warning'
})
const targetsForbidden = computed(
  () => props.state.phase === 'error' && props.state.error instanceof FinanceApiError && props.state.error.kind === 'forbidden',
)
const atLimit = computed(() => props.selected.length >= props.maxSelected)

function isSelected(selector: string): boolean {
  return props.selected.includes(selector)
}

function isDisabled(selector: string): boolean {
  return !isSelected(selector) && atLimit.value
}
</script>

<template>
  <aside class="space-y-3" aria-labelledby="finance-targets-heading" data-testid="finance-targets">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h3 id="finance-targets-heading" class="flex items-center gap-1.5 text-sm font-semibold">
        <ListFilter class="size-4" aria-hidden="true" />
        已授权目标
      </h3>
      <Button
        variant="outline"
        size="sm"
        :disabled="state.phase === 'loading'"
        @click="emit('refresh')"
      >
        <RefreshCw
          :class="state.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''"
          aria-hidden="true"
        />
        刷新
      </Button>
    </div>

    <p class="text-xs leading-relaxed text-muted-foreground">
      目标来自服务端预登记；选择器不是权限。每次读取都会重新校验 Cookie、实例授权与来源栅栏。
      只读，不写入、不修改渠道。
    </p>

    <div
      v-if="initialLoading"
      role="status"
      class="flex items-center gap-2 rounded-md border border-dashed p-3 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取已授权目标…
    </div>

    <Alert
      v-else-if="state.phase === 'error' && state.items.length === 0"
      :variant="errorVariant"
      :data-testid="targetsForbidden ? 'targets-forbidden' : 'targets-error'"
    >
      <ShieldAlert v-if="errorVariant === 'destructive'" class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy.title }}</AlertTitle>
        <AlertDescription>
          {{ errorCopy.detail }}
          <span v-if="targetsForbidden" class="mt-1 block font-medium text-foreground">
            目标列表、续查游标、选择与详情已清除；未结束登录会话，旧的在途读取也已失效。可以重新读取列表。
          </span>
        </AlertDescription>
        <div v-if="targetsForbidden || errorCopy.retryable" class="mt-2">
          <Button variant="outline" size="sm" @click="emit('refresh')">
            {{ targetsForbidden ? '重新读取列表' : '重试' }}
          </Button>
        </div>
      </div>
    </Alert>

    <template v-else-if="state.phase === 'ready' || state.items.length > 0">
      <Alert v-if="state.phase === 'error'" :variant="errorVariant" class="mb-3">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ errorCopy.title }}</AlertTitle>
          <AlertDescription>{{ errorCopy.detail }}</AlertDescription>
          <div v-if="errorCopy.retryable" class="mt-2">
            <Button variant="outline" size="sm" @click="emit('refresh')">重试</Button>
          </div>
        </div>
      </Alert>

      <Alert v-if="state.items.length === 0" data-testid="targets-empty">
        <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>
            {{ state.hasMore ? '当前页没有可见目标，但仍有续查位置' : '没有已授权的财务目标' }}
          </AlertTitle>
          <AlertDescription>
            <template v-if="state.hasMore">
              服务端返回了不透明游标；空页也可能只是跳过了隐藏候选。可以继续查找，不会推断隐藏键。
            </template>
            <template v-else>
              当前账号没有可读取的已登记财务目标；这不等同于零成本或零收入。
            </template>
          </AlertDescription>
          <div v-if="state.hasMore" class="mt-2">
            <Button
              variant="outline"
              size="sm"
              :disabled="state.loadingMore"
              data-testid="targets-continue"
              @click="emit('loadMore')"
            >
              <LoaderCircle
                v-if="state.loadingMore"
                class="animate-spin motion-reduce:animate-none"
                aria-hidden="true"
              />
              <ChevronDown v-else aria-hidden="true" />
              {{ state.loadingMore ? '读取中…' : '继续查找' }}
            </Button>
          </div>
        </div>
      </Alert>

      <template v-else>
        <ul class="max-h-[28rem] space-y-2 overflow-auto pr-1" data-testid="target-list">
          <li v-for="item in state.items" :key="item.selector">
            <label
              class="flex cursor-pointer items-start gap-2.5 rounded-md border p-2.5 transition-colors hover:bg-accent/40"
              :class="isSelected(item.selector) ? 'border-primary/50 bg-accent/30' : ''"
            >
              <Checkbox
                class="mt-0.5"
                :model-value="isSelected(item.selector)"
                :disabled="isDisabled(item.selector)"
                @update:model-value="emit('toggle', item.selector)"
              />
              <span class="min-w-0 space-y-1 text-sm">
                <span class="flex flex-wrap items-center gap-1.5">
                  <span class="font-medium break-words">{{ item.requested_model_label }}</span>
                  <Badge variant="neutral">{{ item.instance_label }}</Badge>
                </span>
                <span class="block text-xs break-words text-muted-foreground">
                  分组 {{ item.group_label }} · 用途 {{ item.purpose }} ·
                  {{ unitLabel(item.billing_unit) }} · {{ item.currency }}
                </span>
                <span class="block font-mono text-xs break-all text-muted-foreground">
                  {{ item.selector }}
                </span>
                <span class="block text-xs text-muted-foreground">
                  比较窗口 {{ formatWindow(item.comparison_window) }}（左闭右开）
                </span>
              </span>
            </label>
          </li>
        </ul>

        <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
          <span>已选 {{ selected.length }} / {{ maxSelected }}</span>
          <div class="flex flex-wrap gap-2">
            <Button v-if="selected.length > 0" variant="ghost" size="sm" @click="emit('clear')">
              <X aria-hidden="true" />
              清除选择
            </Button>
            <Button
              v-if="state.hasMore"
              variant="outline"
              size="sm"
              :disabled="state.loadingMore"
              @click="emit('loadMore')"
            >
              <LoaderCircle
                v-if="state.loadingMore"
                class="animate-spin motion-reduce:animate-none"
                aria-hidden="true"
              />
              <ChevronDown v-else aria-hidden="true" />
              {{ state.loadingMore ? '读取中…' : '继续查找' }}
            </Button>
          </div>
        </div>

        <p v-if="atLimit" class="text-xs text-warning">
          最多同时选择 {{ maxSelected }} 个目标；取消一个再选新的。
        </p>
        <p class="text-xs text-muted-foreground">
          游标原样续查，不自动预取；空页 + 续查位置仍然可分页。
        </p>
      </template>
    </template>

    <p v-else class="rounded-md border border-dashed p-3 text-sm text-muted-foreground">
      尚未读取目标。点击“刷新”读取当前已授权的登记目标。
    </p>

    <p class="sr-only" aria-live="polite">已选 {{ selected.length }} 个目标。</p>
  </aside>
</template>
