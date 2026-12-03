<script setup lang="ts">
import { computed, onActivated, onDeactivated, watch } from 'vue'
import { LayoutDashboard, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { FinanceApi } from '@/api/finance'
import type { OperationsApi } from '@/api/operations'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { useOperationsHome } from '@/composables/useOperationsHome'
import type { AppPage } from '@/lib/app-pages'
import OperationsFinancePanel from './OperationsFinancePanel.vue'
import OperationsPendingPanel from './OperationsPendingPanel.vue'
import OperationsPricePanel from './OperationsPricePanel.vue'
import OperationsRecentPanel from './OperationsRecentPanel.vue'
import OperationsScopePicker from './OperationsScopePicker.vue'
import { describeOperationsError, formatInstant } from './format'

// 运营首页（只读）：待复核、收藏站点内的最低可比目录倍率、最近上新（目前不可用）。
// - 进入只读取范围列表；首页数据只在显式选择后读取，不轮询、不预取、不写入。
// - 财务完整性仍以“财务核对”页为准；这里只提供内部导航，不显示猜测值或零。
// - 角色变化会作废在途读取并重新读取范围，旧角色的数据不会留在界面上。

// Vue 会把未传入的布尔 prop 当成 false，所以必须显式默认 autoLoad=true，进入页面才会读取范围列表。
const props = withDefaults(
  defineProps<{
    role: string
    /** 仅测试注入；生产使用同源客户端。 */
    api?: OperationsApi
    /** 仅测试注入；生产使用同源财务客户端。 */
    financeApi?: FinanceApi
    autoLoad?: boolean
  }>(),
  { autoLoad: true },
)
const emit = defineEmits<{ navigate: [page: AppPage] }>()

const ops = useOperationsHome({ api: props.api, autoLoad: props.autoLoad })
const { choices, home } = ops

let deactivatedOnce = false
onDeactivated(() => {
  deactivatedOnce = true
  ops.deactivate()
})
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  const state = choices.value
  if (state.phase === 'idle' || (state.phase === 'ready' && state.items.length === 0 && !state.hasMore)) {
    void ops.refreshChoices()
    return
  }
  if (home.value.scope !== null && home.value.phase === 'idle') void ops.reload()
})

watch(
  () => props.role,
  () => {
    ops.reset()
    void ops.refreshChoices()
  },
)

const error = computed(() => describeOperationsError(home.value.error))
const loading = computed(() => home.value.phase === 'loading')
const showDenied = computed(() => home.value.phase === 'forbidden' || home.value.phase === 'unauthorized')
</script>

<template>
  <div class="space-y-6" data-testid="operations-home">
    <div class="flex items-start gap-3 rounded-lg border bg-muted/40 p-4">
      <LayoutDashboard class="mt-0.5 size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
      <div class="min-w-0 text-sm">
        <p class="font-medium">运营首页（只读）</p>
        <p class="mt-1 leading-relaxed text-muted-foreground">
          选择一个用途与模型，查看待复核任务、收藏站点内的最低可比目录倍率和最近上新状态。
          待复核是有界扫描，不是待办总数；成本与盈利是否完整以“财务核对”页为准，这里不显示猜测值。
        </p>
      </div>
    </div>

    <div class="grid gap-8 md:grid-cols-[19rem_minmax(0,1fr)] md:items-start">
      <OperationsScopePicker
        :state="choices"
        :selected="home.scope"
        @select="ops.select($event)"
        @load-more="ops.loadMoreChoices()"
        @refresh="ops.refreshChoices()"
      />

      <section class="min-w-0 space-y-4" aria-labelledby="ops-detail-heading">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h2 id="ops-detail-heading" class="text-sm font-semibold">所选范围的运营数据</h2>
          <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span v-if="home.data">服务端读取时间 {{ formatInstant(home.data.as_of) }}</span>
            <Button v-if="home.scope" variant="outline" size="sm" :disabled="loading" @click="ops.reload()">
              <RefreshCw :class="loading ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
              重新读取
            </Button>
          </div>
        </div>

        <p v-if="home.phase === 'idle' && home.scope === null" class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="ops-select-prompt">
          请先在左侧选择一个用途与模型。只有被选中的范围才会发起读取；不会预取，也不会自动刷新。
        </p>
        <p v-else-if="home.phase === 'idle'" class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-state="interrupted">
          上一次读取已中断，没有显示数据。请点击“重新读取”。
        </p>

        <div v-else-if="loading" role="status" class="flex items-center gap-2 rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="ops-loading">
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取所选范围…
        </div>

        <Alert v-else-if="showDenied" variant="destructive" data-testid="ops-denied">
          <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid min-w-0 gap-1">
            <AlertTitle>{{ error.title }}</AlertTitle>
            <AlertDescription>{{ error.detail }}</AlertDescription>
          </div>
        </Alert>

        <Alert v-else-if="home.phase === 'error'" variant="warning" data-testid="ops-error">
          <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid min-w-0 gap-1">
            <AlertTitle>{{ error.title }}</AlertTitle>
            <AlertDescription>{{ error.detail }}</AlertDescription>
            <div v-if="error.retryable" class="mt-2">
              <Button variant="outline" size="sm" @click="ops.reload()">重试</Button>
            </div>
          </div>
        </Alert>

        <template v-else-if="home.phase === 'ready' && home.data">
          <div class="grid min-w-0 gap-4 lg:grid-cols-2">
            <OperationsPendingPanel :pending="home.data.pending_approvals" @open-intake="emit('navigate', 'intake')" />
            <OperationsPricePanel :saved="home.data.saved_site_groups" @open-finance="emit('navigate', 'finance')" />
          </div>
          <OperationsRecentPanel :recent="home.data.recent_listing" />
        </template>
      </section>
    </div>

    <!-- 财务区块独立于目录范围：默认收起、主动打开才读取；角色变化时重新挂载为收起状态。 -->
    <OperationsFinancePanel :key="role" :api="financeApi" />
  </div>
</template>
