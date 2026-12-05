<script setup lang="ts">
import { computed, onActivated, onDeactivated } from 'vue'
import { Banknote, Info, LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { FinanceApi } from '@/api/finance'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { useFinance } from '@/composables/useFinance'
import FinanceDetailPanel from './FinanceDetailPanel.vue'
import FinanceTargetSelector from './FinanceTargetSelector.vue'
import { describeFinanceError, formatRecordedAt } from './format'

// 财务总览（只读）：成本与盈利核对。
// - 独立页面，可日后放进运营首页；这里不修改导航、全局样式或其他页面。
// - 只对“当前列表里被显式选中”的目标发起读取；不轮询、不预取、不写入。
// - 没有目录端点，所以不展示待办数量、最近上新、常用分组、排名或最低折算倍率。
// - 各目标独立展示：不做跨目标、跨币种求和，也不拼接倍率。

const props = withDefaults(
  defineProps<{
    /** 仅测试注入；生产使用同源客户端。 */
    api?: FinanceApi
    autoLoad?: boolean
  }>(),
  { autoLoad: true },
)

const finance = useFinance({ api: props.api, autoLoad: props.autoLoad })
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

// KeepAlive 下离开页面只是停用：取消在途读取并栅栏化旧响应，不留后台请求。
onDeactivated(() => {
  deactivatedOnce = true
  deactivate()
})

// 重新激活：保留已加载的目标；若上次被中断，则按当前选择重新读取，不预取其他目标。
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
const showDenied = computed(
  () => details.value.phase === 'forbidden' || details.value.phase === 'unauthorized',
)
const showDetailError = computed(() => details.value.phase === 'error')
const requestedCount = computed(() => details.value.requestedTargets.length)
</script>

<template>
  <div class="space-y-6" data-testid="finance-overview">
    <div class="flex items-start gap-3 rounded-lg border bg-card px-4 py-3">
      <Banknote class="mt-0.5 size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
      <div class="min-w-0 flex-1 text-sm">
        <p class="font-medium">成本与盈利核对（只读）</p>
        <p class="mt-0.5 text-[11px] text-muted-foreground">
          选择已授权的登记目标，查看该目标在精确口径下的收入、成本与覆盖证据；各目标独立展示。
        </p>
        <details class="mt-1">
          <summary class="cursor-pointer text-[11px] text-muted-foreground hover:text-foreground">口径与边界</summary>
          <p class="mt-1 text-[11px] leading-5 text-muted-foreground">
            证据不完整、未封窗、过期或未结算时只显示已知小计，
            <strong class="font-medium text-foreground">不会</strong>变成完整成本、毛利、亏损或实付倍率；
            合成样本不代表生产损益。建议只读，需人工复核，没有路由控制；不做跨目标或跨币种合计。
          </p>
        </details>
      </div>
    </div>

    <div class="grid gap-6 md:grid-cols-[18rem_minmax(0,1fr)] md:items-start">
      <!-- 主：左侧已授权目标；从：右侧被显式选中的目标详情，选择前不读取。 -->
      <div class="min-w-0 space-y-2" data-testid="finance-master">
        <FinanceTargetSelector
          :state="targets"
          :selected="selection"
          @toggle="toggleTarget($event)"
          @load-more="loadMoreTargets()"
          @refresh="refreshTargets()"
          @clear="clearSelection()"
        />
        <p class="text-[11px] text-muted-foreground" data-testid="finance-target-count">
          已读取 {{ targets.items.length }} 个授权目标{{ targets.hasMore ? ' · 仍有续查位置' : '' }}
        </p>
      </div>

      <section
        class="min-w-0 space-y-4"
        aria-labelledby="finance-details-heading"
        data-testid="finance-detail-region"
      >
        <div class="flex flex-wrap items-center justify-between gap-2">
          <div class="flex flex-wrap items-baseline gap-2">
            <h3 id="finance-details-heading" class="text-sm font-semibold">目标详情</h3>
            <span class="text-[11px] text-muted-foreground">已选 {{ selection.length }} 个目标</span>
          </div>
          <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span v-if="details.asOf !== null">服务端读取时间 {{ formatRecordedAt(details.asOf) }}</span>
            <Button
              v-if="selection.length > 0"
              variant="outline"
              size="sm"
              :disabled="detailsLoading"
              @click="retryDetails()"
            >
              <RefreshCw
                :class="detailsLoading ? 'animate-spin motion-reduce:animate-none' : ''"
                aria-hidden="true"
              />
              重新读取
            </Button>
          </div>
        </div>

        <p
          v-if="selection.length === 0"
          class="rounded-md border border-dashed p-4 text-sm text-muted-foreground"
          data-testid="finance-select-prompt"
        >
          请从左侧选择一个或多个目标。只有被选中的目标才会发起读取；不会预取，也不会自动刷新。
        </p>

        <div
          v-else-if="detailsLoading"
          role="status"
          class="flex items-center gap-2 rounded-md border border-dashed p-4 text-sm text-muted-foreground"
          data-testid="finance-details-loading"
        >
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取 {{ requestedCount }} 个目标的财务详情…
        </div>

        <Alert v-else-if="showDenied" variant="destructive" data-testid="finance-denied">
          <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ detailError.title }}</AlertTitle>
            <AlertDescription>{{ detailError.detail }}</AlertDescription>
          </div>
        </Alert>

        <Alert v-else-if="showDetailError" variant="warning" data-testid="finance-error">
          <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid gap-1">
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
            <AlertDescription>
              以上目标各自独立展示。没有跨目标、跨币种或跨口径的合计、全站毛利或拼接倍率。
            </AlertDescription>
          </Alert>
        </template>
      </section>
    </div>
  </div>
</template>
