<script setup lang="ts">
import { computed } from 'vue'
import { ClipboardCheck, Info, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { PendingApprovals } from '@/api/operations'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { pendingReasonCopy } from './format'

// 待复核：有界扫描的结果，不是全局待办数量。返回条数只是“这次能打开复核的任务”，
// 已检查数、省略数与截断各自单独说明；截断时明确还可能有未检查的任务。

const props = defineProps<{ pending: PendingApprovals }>()
const emit = defineEmits<{ openIntake: [] }>()

const reason = computed(() => pendingReasonCopy(props.pending.reason))
</script>

<template>
  <section class="min-w-0 space-y-3 rounded-lg border bg-card p-4" aria-labelledby="ops-pending-heading" data-testid="ops-pending">
    <h3 id="ops-pending-heading" class="flex items-center gap-2 text-sm font-semibold">
      <ClipboardCheck class="size-4" aria-hidden="true" />
      待复核的入库任务
    </h3>

    <Alert v-if="pending.state === 'forbidden'" variant="warning" data-state="forbidden">
      <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <AlertDescription>
        当前账号没有审批绑定权限，或没有对应实例的授权，所以这里没有扫描任何任务。
        这不是“没有待办”。
      </AlertDescription>
    </Alert>

    <Alert v-else-if="pending.state === 'unavailable'" variant="warning" data-state="unavailable">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <AlertDescription>{{ reason ?? '待复核暂时无法读取。' }}</AlertDescription>
    </Alert>

    <template v-else>
      <p class="text-sm" data-testid="ops-pending-summary">
        本次检查了 {{ pending.scanned }} 条候选，其中 {{ pending.items.length }} 条可以打开复核，
        {{ pending.omitted }} 条被省略。
      </p>
      <Alert v-if="pending.truncated" variant="warning" data-state="truncated">
        <Info class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <AlertDescription>
          检查数量已达 50 条上限，仍可能有没有检查到的待审批任务。这里不是待办总数，也不能据此认为已经处理完。
        </AlertDescription>
      </Alert>
      <p v-if="reason" class="text-xs leading-relaxed text-muted-foreground" data-state="omitted">{{ reason }}</p>

      <p v-if="pending.items.length === 0" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-state="no-items">
        这次检查没有可打开复核的任务。已检查的范围有限，这不等于所有渠道都没有待办。
      </p>
      <ul v-else class="space-y-2" aria-label="可复核任务">
        <li v-for="job in pending.items" :key="job.job_id" class="min-w-0 rounded-md border p-2.5 text-sm">
          <div class="flex flex-wrap items-center gap-2">
            <span class="font-medium break-all">{{ job.job_id }}</span>
            <Badge variant="neutral">模拟规则预检</Badge>
          </div>
          <p class="mt-1 text-xs break-all text-muted-foreground">
            规则 {{ job.rule_id }}（版本 {{ job.rule_version }}）· 实例 #{{ job.instance_id }} · 线路 {{ job.line_id }}
          </p>
        </li>
      </ul>
      <p class="text-xs leading-relaxed text-muted-foreground">
        “可复核”只代表可以打开复核，不代表同意接入或线上健康；复核与批准在“渠道入库”页以正式审批为准。
      </p>
    </template>

    <Button variant="outline" size="sm" data-testid="ops-open-intake" @click="emit('openIntake')">前往“渠道入库”</Button>
  </section>
</template>
