<script setup lang="ts">
import { computed, onActivated, onDeactivated } from 'vue'
import { Info, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { FinanceApi } from '@/api/finance'
import FinanceDetailPanel from '@/components/finance/FinanceDetailPanel.vue'
import FinanceTargetSelector from '@/components/finance/FinanceTargetSelector.vue'
import { describeFinanceError, formatRecordedAt } from '@/components/finance/format'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { useFinance } from '@/composables/useFinance'

// 运营首页内的财务核对（只读）：只在操作者主动打开区块时才挂载本组件，挂载即读取已授权目标列表。
// - 复用既有 useFinance 状态机：目标只来自服务端登记列表，只对显式选中的选择器读取详情。
// - 不从目录用途/模型推导财务权限，不自动选择、不轮询、不预取详情。
// - 关闭区块、切换角色、会话变化都会卸载本组件：在途请求被取消，迟到响应不会写入界面。

const props = defineProps<{ api?: FinanceApi }>()

const finance = useFinance({ api: props.api })
const {
  targets,
  selection,
  details,
  choiceBySelector,
  loadMoreTargets,
  refreshTargets,
  toggleTarget,
  clearSelection,
  retryDetails,
  deactivate,
} = finance

let deactivatedOnce = false

// KeepAlive 下离开运营首页只是停用：取消在途读取并栅栏化旧响应，不留后台请求。
onDeactivated(() => {
  deactivatedOnce = true
  deactivate()
})

// 重新激活：保留已加载的目标；若上次被中断，只按当前选择重读，不预取其他目标。
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  if (targets.value.phase === 'idle' || (targets.value.phase === 'ready' && targets.value.items.length === 0 && !targets.value.hasMore)) {
    void refreshTargets()
    return
  }
  if (selection.value.length > 0 && details.value.phase !== 'ready') void retryDetails()
})

const detailError = computed(() => describeFinanceError(details.value.error))
const detailsLoading = computed(() => details.value.phase === 'loading')
const showDenied = computed(() => details.value.phase === 'forbidden' || details.value.phase === 'unauthorized')
const showDetailError = computed(() => details.value.phase === 'error')
const requestedCount = computed(() => details.value.requestedTargets.length)
</script>

<template>
  <div class="grid gap-6 lg:grid-cols-[18rem_minmax(0,1fr)] lg:items-start" data-testid="ops-finance-body">
    <FinanceTargetSelector
      :state="targets"
      :selected="selection"
      @toggle="toggleTarget($event)"
      @load-more="loadMoreTargets()"
      @refresh="refreshTargets()"
      @clear="clearSelection()"
    />

    <section class="min-w-0 space-y-3" aria-labelledby="ops-finance-details-heading">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <h3 id="ops-finance-details-heading" class="text-sm font-semibold">目标详情</h3>
        <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <span v-if="details.asOf !== null">服务端读取时间 {{ formatRecordedAt(details.asOf) }}</span>
          <Button v-if="selection.length > 0" variant="outline" size="sm" :disabled="detailsLoading" @click="retryDetails()">
            <RefreshCw :class="detailsLoading ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
            重新读取
          </Button>
        </div>
      </div>

      <p v-if="selection.length === 0" class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="ops-finance-prompt">
        请从左侧选择一个或多个目标。只有被选中的目标才会发起读取；不会预取，也不会自动刷新。
      </p>

      <div v-else-if="detailsLoading" role="status" class="flex items-center gap-2 rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="ops-finance-loading">
        <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取 {{ requestedCount }} 个目标的财务详情…
      </div>

      <Alert v-else-if="showDenied" variant="destructive" data-testid="ops-finance-denied">
        <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid min-w-0 gap-1">
          <AlertTitle>{{ detailError.title }}</AlertTitle>
          <AlertDescription>{{ detailError.detail }}</AlertDescription>
        </div>
      </Alert>

      <Alert v-else-if="showDetailError" variant="warning" data-testid="ops-finance-error">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid min-w-0 gap-1">
          <AlertTitle>{{ detailError.title }}</AlertTitle>
          <AlertDescription>{{ detailError.detail }}</AlertDescription>
          <div v-if="detailError.retryable" class="mt-2">
            <Button variant="outline" size="sm" @click="retryDetails()">重试</Button>
          </div>
        </div>
      </Alert>

      <template v-else-if="details.phase === 'ready'">
        <ul class="space-y-4">
          <li v-for="item in details.items" :key="item.target">
            <FinanceDetailPanel :detail="item" :choice="choiceBySelector.get(item.target) ?? null" />
          </li>
        </ul>
        <Alert v-if="details.items.length > 1">
          <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <AlertDescription>以上目标各自独立展示。没有跨目标、跨币种或跨口径的合计、全站毛利或拼接倍率。</AlertDescription>
        </Alert>
      </template>
    </section>
  </div>
</template>
