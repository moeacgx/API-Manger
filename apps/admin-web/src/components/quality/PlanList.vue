<script setup lang="ts">
import { computed } from 'vue'
import { LoaderCircle, Plus, TriangleAlert } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { PlanListState, PlanRow } from '@/composables/useQuality'
import { describeQualityError } from '@/lib/quality-error'
import {
  formatInt,
  formatPeriodic,
  planEnabledCopy,
  type CopyWithIcon,
} from '@/lib/quality-format'

// 方案列表：稳定键是主识别，名称与状态来自逐个读取的方案详情。
// 列表项只有 key/version，因此这里按行懒加载，不用未返回的字段拼状态。

const props = defineProps<{
  state: PlanListState
  selectedKey: string | null
}>()

const emit = defineEmits<{
  select: [key: string]
  create: []
  retry: []
  'load-more': []
}>()

const rows = computed(() => props.state.rows)

function titleOf(row: PlanRow): string {
  return row.detail?.spec.name?.trim() || row.key
}

// 未读到详情时用“读取中”兜底；模板只在有 detail 时渲染这个徽标。
function enabledCopy(row: PlanRow): CopyWithIcon {
  return row.detail
    ? planEnabledCopy(row.detail.spec)
    : { text: '读取中', tone: 'neutral', icon: LoaderCircle }
}

function versionOf(row: PlanRow): number {
  return row.detail?.version ?? row.version
}

function periodicOf(row: PlanRow): string {
  return row.detail ? formatPeriodic(row.detail.spec) : '读取中'
}

function budgetOf(row: PlanRow): string | null {
  if (!row.detail) return null
  return `${formatInt(row.detail.reserved.requests)} / ${formatInt(
    row.detail.spec.plan_budget.requests,
  )} 次`
}

interface RowView {
  row: PlanRow
  title: string
  enabled: CopyWithIcon
  version: number
  periodic: string
  budget: string | null
}

const rowsView = computed<RowView[]>(() =>
  rows.value.map((row) => ({
    row,
    title: titleOf(row),
    enabled: enabledCopy(row),
    version: versionOf(row),
    periodic: periodicOf(row),
    budget: budgetOf(row),
  })),
)

function errorCopy() {
  return describeQualityError(props.state.error)
}
</script>

<template>
  <section aria-labelledby="plan-list-title" class="space-y-3">
    <div class="flex items-center justify-between gap-2">
      <h2 id="plan-list-title" class="text-sm font-semibold">正式方案</h2>
      <Button variant="outline" size="sm" @click="emit('create')">
        <Plus aria-hidden="true" />
        新建
      </Button>
    </div>
    <p class="text-xs leading-relaxed text-muted-foreground">
      稳定键上累计预算；每次保存都会产生新版本并废止旧排队。
    </p>

    <div
      v-if="state.phase === 'loading' && rows.length === 0"
      role="status"
      class="flex items-center gap-2 rounded-lg border bg-card p-3 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取方案…
    </div>

    <Alert v-else-if="state.phase === 'error' && rows.length === 0" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ errorCopy().title }}</AlertTitle>
        <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
        <div class="mt-2">
          <Button variant="outline" size="sm" @click="emit('retry')">重试</Button>
        </div>
      </div>
    </Alert>

    <div
      v-else-if="rows.length === 0"
      class="rounded-lg border border-dashed bg-card p-4 text-sm"
    >
      <p class="font-medium">还没有正式方案</p>
      <p class="mt-1 text-muted-foreground">
        新建方案后先保持停用；从目录挑选线路、确认测项与预算，再显式启用。
      </p>
    </div>

    <ul v-else class="max-h-72 space-y-1 overflow-y-auto pr-1 md:max-h-[calc(100dvh-18rem)]">
      <li v-for="item in rowsView" :key="item.row.key">
        <button
          type="button"
          class="w-full rounded-md border border-transparent px-3 py-2 text-left transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          :class="
            item.row.key === selectedKey
              ? 'border-primary/60 bg-accent text-accent-foreground'
              : 'bg-card'
          "
          :aria-current="item.row.key === selectedKey ? 'true' : undefined"
          @click="emit('select', item.row.key)"
        >
          <span class="block truncate text-sm font-medium">{{ item.title }}</span>
          <span class="mt-0.5 block truncate font-mono text-xs text-muted-foreground">
            {{ item.row.key }}
          </span>

          <span class="mt-1.5 flex flex-wrap items-center gap-1.5">
            <Badge
              v-if="item.row.detail"
              :variant="item.enabled.tone"
              class="px-2 py-0 text-xs"
            >
              <component :is="item.enabled.icon" aria-hidden="true" />
              {{ item.enabled.text }}
            </Badge>
            <span class="text-xs text-muted-foreground tabular-nums">v{{ item.version }}</span>
            <span class="text-xs text-muted-foreground">{{ item.periodic }}</span>
          </span>

          <span
            v-if="item.row.phase === 'loading'"
            class="mt-1 flex items-center gap-1.5 text-xs text-muted-foreground"
          >
            <LoaderCircle class="size-3 animate-spin motion-reduce:animate-none" aria-hidden="true" />
            读取方案详情…
          </span>
          <span v-else-if="item.row.phase === 'forbidden'" class="mt-1 block text-xs text-warning">
            当前账号无权查看这个方案的实例范围
          </span>
          <span v-else-if="item.row.phase === 'error'" class="mt-1 block text-xs text-danger">
            读取失败
          </span>
          <span
            v-else-if="item.budget"
            class="mt-1 block text-xs text-muted-foreground tabular-nums"
          >
            已预留 {{ item.budget }}
          </span>
        </button>
      </li>
    </ul>

    <Button
      v-if="state.hasMore"
      variant="ghost"
      size="sm"
      class="w-full"
      @click="emit('load-more')"
    >
      加载更多方案
    </Button>
  </section>
</template>
