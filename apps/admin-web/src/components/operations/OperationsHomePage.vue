<script setup lang="ts">
import { computed, onActivated, onDeactivated, watch } from 'vue'
import { LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/vue'
import type { IntakeApi } from '@/api/intake'
import type { DemoAlert, DemoCost, OperationsApi } from '@/api/operations'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { useOperationsHome } from '@/composables/useOperationsHome'
import { useOperationsTodos } from '@/composables/useOperationsTodos'
import type { AppPage } from '@/lib/app-pages'
import OperationsDashboard from './OperationsDashboard.vue'
import OperationsPendingPanel from './OperationsPendingPanel.vue'
import OperationsPricePanel from './OperationsPricePanel.vue'
import OperationsRecentPanel from './OperationsRecentPanel.vue'
import OperationsScopePicker from './OperationsScopePicker.vue'
import { describeOperationsError } from './format'

// 运营首页（只读）：首屏依次为「待我处理」「最近上新」「常用分组成本」，范围选择下沉到成本区。
// - 进入后自动读取首个已授权范围作为默认范围，不遍历多个范围、不写入；范围可在成本区切换。
// - 待办来自 GET /operations/home 的权威待复核结果；名称来自同源 GET /intake/jobs/{id}，
//   并与待办逐项核对后才显示。点待办按精确 job_id 直达试渠队列并展开，不自动审批。
// - 页内不再挂载财务目标选择器；完整核对走独立“财务核对”页，这里只保留入口与按种类的模拟提醒。
// - 财务完整性仍以“财务核对”页为准；这里不显示猜测值或零，无证据时如实显示。

const props = withDefaults(
  defineProps<{
    role: string
    /** 仅测试注入；生产使用同源客户端。 */
    api?: OperationsApi
    /** 仅测试注入；生产使用同源入库客户端（读取待办任务详情）。 */
    intakeApi?: Pick<IntakeApi, 'fetchJob'>
    autoLoad?: boolean
  }>(),
  { autoLoad: true },
)
const emit = defineEmits<{ navigate: [page: AppPage]; directory: [tab: 'all' | 'groups' | 'models' | 'collected']; openJob: [id: string] }>()

const ops = useOperationsHome({ api: props.api, autoLoad: props.autoLoad, autoSelectDefault: true })
const { choices, home } = ops
const todos = useOperationsTodos({ api: props.intakeApi })
const todoDetails = todos.details

// 本机合成演示投影：只在回环宿主由 API 解码层给出；正式服务没有。
// 用共享空数组保持模板里的同一引用，避免每次渲染都新建集合。
const EMPTY_ALERTS: DemoAlert[] = []
const EMPTY_COSTS: DemoCost[] = []
const demoAlerts = computed<DemoAlert[]>(() => home.value.data?.demo_home?.alerts ?? EMPTY_ALERTS)
const demoCosts = computed<DemoCost[]>(() => home.value.data?.demo_home?.costs ?? EMPTY_COSTS)

// 首屏待办状态：无授权范围或读取失败时为“暂不可核对”，与“真正无待办”区分。
const todoState = computed<'loading' | 'unavailable' | 'ready'>(() => {
  const c = choices.value
  const h = home.value
  if (c.phase === 'loading') return 'loading'
  if (c.phase === 'error') return 'unavailable'
  if (c.phase === 'ready' && c.items.length === 0) return 'unavailable'
  if (h.phase === 'loading') return 'loading'
  if (h.phase === 'forbidden' || h.phase === 'unauthorized' || h.phase === 'error') return 'unavailable'
  if (h.phase === 'ready' && h.data) return 'ready'
  return 'unavailable'
})

const todoReason = computed<'no-scope' | 'load-error' | null>(() => {
  if (todoState.value !== 'unavailable') return null
  const c = choices.value
  if (c.phase === 'ready' && c.items.length === 0) return 'no-scope'
  if (c.phase === 'error') return 'load-error'
  return 'load-error'
})

// 只在首页数据就绪时读取待办详情；数据变化（切换范围/重新读取）时整体失效并重读。
watch(
  () => home.value.data,
  (data) => {
    if (data && data.pending_approvals.state === 'ready_to_review') {
      todos.load(data.pending_approvals.items)
    } else {
      todos.clear()
    }
  },
)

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
  // 离开首页时可能已保存账号登录信息，返回后重新读取当前收藏分组的报价范围。
  if (home.value.scope !== null && (home.value.phase === 'idle' || home.value.phase === 'ready')) void ops.reload()
})

watch(
  () => props.role,
  () => {
    ops.reset()
    todos.clear()
    void ops.refreshChoices()
  },
)

const error = computed(() => describeOperationsError(home.value.error))
const loading = computed(() => home.value.phase === 'loading')
const showDenied = computed(() => home.value.phase === 'forbidden' || home.value.phase === 'unauthorized')
const hasScope = computed(() => home.value.scope !== null)
/** 价格面板就绪时由它自带的“常用分组成本”标题命名本区，避免同屏出现两个同名标题。 */
const priceReady = computed(() => home.value.phase === 'ready' && home.value.data !== null)
</script>

<template>
  <div class="space-y-4" data-testid="operations-home">
    <OperationsDashboard v-if="autoLoad && !api" overview @navigate="emit('navigate',$event)" @directory="emit('directory',$event)" />
    <details class="space-y-4" :open="!autoLoad || !!api">
      <summary class="cursor-pointer text-sm font-medium">待处理事项、最近上新与分组成本</summary>

    <!-- 首屏第一块：待我处理（权威待复核结果 + 本机演示提醒）。 -->
    <OperationsPendingPanel
      :state="todoState"
      :reason="todoReason"
      :pending="home.data?.pending_approvals ?? null"
      :details="todoDetails"
      :alerts="demoAlerts"
      @open-intake="emit('navigate', 'intake')"
      @open-job="emit('openJob', $event)"
      @navigate="emit('navigate', $event)"
    />

    <!-- 首屏第二块：最近上新（区分可用/不可用/无效/未知形态，不伪造）。 -->
    <OperationsRecentPanel v-if="home.data" :recent="home.data.recent_listing" />
    <p v-else class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="ops-recent-idle">
      最近上新随运营数据一起读取；当前还没有可显示的已验真记录。
    </p>

    <!-- 首屏第三块：常用分组成本（范围选择下沉到这一区，已有精确范围时收成一行摘要）。 -->
    <section
      class="min-w-0 space-y-2.5"
      :aria-labelledby="priceReady ? 'ops-price-heading' : 'ops-cost-heading'"
      data-testid="ops-cost-section"
    >
      <div class="flex flex-wrap items-center justify-between gap-2">
        <h2 v-if="!priceReady" id="ops-cost-heading" class="text-sm font-semibold">常用分组成本</h2>
        <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <Button v-if="hasScope" variant="ghost" size="sm" :disabled="loading" @click="ops.reload()">
            <RefreshCw :class="loading ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
            重新读取
          </Button>
        </div>
      </div>

      <OperationsScopePicker
        :state="choices"
        :selected="home.scope"
        @select="ops.select($event)"
        @load-more="ops.loadMoreChoices()"
        @refresh="ops.refreshChoices()"
      />

      <p v-if="todoState === 'loading'" role="status" class="flex items-center gap-2 rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="ops-loading">
        <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取所选范围…
      </p>

      <Alert v-else-if="showDenied" variant="destructive" data-testid="ops-denied">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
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

      <OperationsPricePanel
        v-else-if="home.phase === 'ready' && home.data"
        :saved="home.data.saved_site_groups"
        :demo-costs="demoCosts"
        @open-finance="emit('navigate', 'finance')"
      />
    </section>
    </details>
  </div>
</template>
