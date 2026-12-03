<script setup lang="ts">
import { ref } from 'vue'
import { Banknote, ChevronRight, X } from '@lucide/vue'
import type { FinanceApi } from '@/api/finance'
import { Button } from '@/components/ui/button'
import OperationsFinanceBody from './OperationsFinanceBody.vue'

// 运营首页的财务核对区块（只读）：默认收起，不读取任何财务数据。
// - 只有操作者点击“读取已授权财务目标”才挂载内部组件并读取登记目标列表；关闭即卸载并取消在途读取。
// - 财务目标来自服务端登记列表，与上方的目录用途/模型范围互不推导；目录倍率不会冒充实际倍率。
// - 没有写入口、路由控制、轮询或预取；独立的“财务核对”页与既有导航保持不变。

defineProps<{ api?: FinanceApi }>()

const opened = ref(false)
</script>

<template>
  <section class="min-w-0 space-y-3 rounded-lg border bg-card p-4" aria-labelledby="ops-finance-heading" data-testid="ops-finance">
    <div class="flex flex-wrap items-start justify-between gap-2">
      <div class="min-w-0 space-y-1">
        <h2 id="ops-finance-heading" class="flex items-center gap-2 text-sm font-semibold">
          <Banknote class="size-4" aria-hidden="true" />
          已授权目标的成本与盈利核对
        </h2>
        <p class="text-xs leading-relaxed text-muted-foreground">
          只读。证据不完整、未封窗、过期或未结算时只显示已知小计，不会变成完整成本、毛利、亏损或实付倍率；
          合成样本不代表生产损益；建议需人工复核，没有路由控制。
        </p>
      </div>
      <Button
        v-if="!opened"
        variant="outline"
        size="sm"
        aria-expanded="false"
        aria-controls="ops-finance-region"
        data-testid="ops-finance-open"
        @click="opened = true"
      >
        <ChevronRight aria-hidden="true" />
        读取已授权财务目标
      </Button>
      <Button
        v-else
        variant="ghost"
        size="sm"
        aria-expanded="true"
        aria-controls="ops-finance-region"
        data-testid="ops-finance-close"
        @click="opened = false"
      >
        <X aria-hidden="true" />
        关闭财务区块
      </Button>
    </div>

    <p v-if="!opened" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-testid="ops-finance-idle">
      默认不读取财务数据。点击右上按钮后才读取已授权的登记目标列表，选择目标后才读取该目标的详情。
      这里的目标与上方的目录范围互不推导，目录报价也不会被当作实际倍率。
    </p>
    <div v-else id="ops-finance-region">
      <OperationsFinanceBody :api="api" />
    </div>
  </section>
</template>
