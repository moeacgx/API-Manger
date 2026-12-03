<script setup lang="ts">
import { computed, watch } from 'vue'
import { CircleHelp, History, LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/vue'
import type { SourceHistoryItem, SourceKind, SourceReceipt } from '@/api/sources'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { useSources } from '@/composables/useSources'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import { formatTimestamp } from '@/lib/catalog-format'
import { fetchStateCopy, receiptStatusCopy, sourceFieldText } from '@/lib/discovery-format'
import SourceLink from './SourceLink.vue'
import StatusBadge from './StatusBadge.vue'

// 来源与回执：能力、最新与上次成功回执、固定路径刷新、来源记录分页。
// 是否可刷新只看服务端声明；结果未知时只查询同一操作，不再刷新。
// 刷新成功只代表资料导入，不授权、不收录、不上架，也不是同步。
const props = defineProps<{
  siteId: string
  sources: ReturnType<typeof useSources>
}>()

const KIND_LABEL: Record<SourceKind, string> = {
  price_ai: 'PriceAI 导出',
  veridrop: 'Veridrop 导出',
  original_new_api: '原站 New API',
  administrator: '管理员资料',
}

const caps = computed(() => props.sources.capabilities.value)
const attempts = computed(() => props.sources.attempts.value)
const receipts = computed(() => props.sources.receipts.value)
const history = computed(() => props.sources.history.value)
const sourceList = computed(() => caps.value.data?.sources ?? [])

watch(
  () => props.siteId,
  (id) => {
    void props.sources.loadHistory(id)
  },
  { immediate: true },
)

watch(
  sourceList,
  (list) => {
    for (const entry of list) {
      if (!receipts.value[entry.id]) void props.sources.loadReceipts(entry.id)
    }
  },
  { immediate: true },
)

function receiptView(value: SourceReceipt | null | undefined) {
  if (!value) return null
  return { ...receiptStatusCopy(value.status), time: formatTimestamp(value.captured_at) }
}

function receiptRows(id: string) {
  const data = receipts.value[id]?.data
  return [
    { label: '最新回执', view: receiptView(data?.latest) },
    { label: '上次成功', view: receiptView(data?.last_success) },
  ]
}

function attemptView(id: string) {
  const attempt = attempts.value[id]
  if (!attempt) return null
  if (attempt.phase === 'sending') {
    return { tone: 'neutral' as const, text: '正在发送刷新请求…', check: false, checking: false }
  }
  if (attempt.phase === 'unknown') {
    const base = attempt.state
      ? fetchStateCopy(attempt.state).text
      : '结果未知，等待核对：只查询这次操作，不要重新刷新'
    const extra = attempt.error ? `（${describeCatalogError(attempt.error).title}）` : ''
    return { tone: 'warning' as const, text: base + extra, check: true, checking: attempt.checking }
  }
  if (attempt.phase === 'not_recorded') {
    return { tone: 'neutral' as const, text: '服务端没有这次操作的记录，可以重新发起刷新', check: false, checking: false }
  }
  if (attempt.phase === 'rejected') {
    return { tone: 'danger' as const, text: `被拒绝：${describeCatalogError(attempt.error).title}`, check: false, checking: false }
  }
  const copy = fetchStateCopy(attempt.state ?? 'failed')
  return { tone: copy.tone, text: copy.text, check: false, checking: false }
}

function fieldEntries(item: SourceHistoryItem) {
  return Object.entries(item.raw_snapshot.fields)
}

function attemptBusy(id: string): boolean {
  return attempts.value[id]?.phase === 'sending'
}

const capsError = computed(() => (caps.value.phase === 'error' ? describeCatalogError(caps.value.error) : null))
const historyError = computed(() => (history.value.phase === 'error' ? describeCatalogError(history.value.error) : null))
</script>

<template>
  <section aria-labelledby="sources-panel-title" class="space-y-6">
    <div>
      <h3 id="sources-panel-title" class="text-sm font-semibold text-foreground">来源与回执</h3>
      <p class="mt-0.5 text-xs text-muted-foreground">
        刷新只按服务端固定路径读取已登记的来源；成功只代表资料导入，不授权、不收录、不上架，也不是同步。
      </p>
    </div>

    <p v-if="caps.phase === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取来源能力…
    </p>
    <Alert v-else-if="capsError" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ capsError.title }}</AlertTitle>
        <AlertDescription>{{ capsError.detail }}</AlertDescription>
        <div v-if="isRetryable(caps.error)">
          <Button variant="outline" size="sm" class="mt-2" @click="sources.loadCapabilities()">重试</Button>
        </div>
      </div>
    </Alert>
    <p v-else-if="caps.phase === 'ready' && sourceList.length === 0" class="text-sm text-muted-foreground">
      服务端没有登记任何来源，因此没有可刷新或可导入的来源。
    </p>

    <ul v-if="sourceList.length" class="divide-y border-y">
      <li v-for="entry in sourceList" :key="entry.id" class="py-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div class="min-w-0">
            <p class="text-sm font-medium text-foreground">{{ KIND_LABEL[entry.kind] }}</p>
            <p class="font-mono text-xs break-all text-muted-foreground">{{ entry.id }}</p>
            <div class="mt-1 flex flex-wrap gap-1">
              <StatusBadge :tone="entry.enabled ? 'success' : 'neutral'">{{ entry.enabled ? '已启用' : '已禁用' }}</StatusBadge>
              <StatusBadge :tone="entry.permission_configured ? 'success' : 'warning'">
                {{ entry.permission_configured ? '许可已登记' : '许可未登记或已过期' }}
              </StatusBadge>
              <StatusBadge>{{ entry.acquisition === 'server_fetch' ? '服务端固定路径' : '管理员结构化导入' }}</StatusBadge>
            </div>
          </div>
          <div class="flex max-w-xs flex-col items-end gap-1">
            <Button
              v-if="sources.canRefresh(entry.id) && attemptView(entry.id)?.check !== true"
              type="button"
              size="sm"
              variant="outline"
              data-action="refresh"
              :aria-label="`刷新来源 ${entry.id}`"
              title="按服务端固定路径刷新一次；结果未知时只能查询，不会重复请求"
              :disabled="attemptBusy(entry.id)"
              @click="sources.refresh(entry.id)"
            >
              <LoaderCircle v-if="attemptBusy(entry.id)" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
              <RefreshCw v-else aria-hidden="true" />
              刷新
            </Button>
            <p v-else-if="!sources.canRefresh(entry.id)" class="text-right text-xs text-muted-foreground">
              {{ sources.refreshBlockReason(entry.id) }}
            </p>
          </div>
        </div>

        <div v-if="attemptView(entry.id)" role="status" class="mt-2 flex flex-wrap items-center gap-2">
          <StatusBadge :tone="attemptView(entry.id)!.tone" :icon="attemptView(entry.id)!.check ? CircleHelp : undefined">
            {{ attemptView(entry.id)!.text }}
          </StatusBadge>
          <Button
            v-if="attemptView(entry.id)!.check"
            type="button"
            size="sm"
            variant="outline"
            data-action="check-op"
            :disabled="attemptView(entry.id)!.checking"
            @click="sources.checkOperation(entry.id)"
          >
            查询操作结果
          </Button>
        </div>

        <dl class="mt-2 grid gap-2 text-xs sm:grid-cols-2">
          <div v-for="row in receiptRows(entry.id)" :key="row.label">
            <dt class="text-muted-foreground">{{ row.label }}</dt>
            <dd class="mt-0.5 flex flex-wrap items-center gap-1">
              <template v-if="row.view">
                <StatusBadge :tone="row.view.tone">{{ row.view.text }}</StatusBadge>
                <span class="text-muted-foreground">采集于 {{ row.view.time }}</span>
              </template>
              <span v-else class="text-muted-foreground">
                {{ receipts[entry.id]?.phase === 'error' ? '回执暂时无法读取' : '尚无记录' }}
              </span>
            </dd>
          </div>
        </dl>
      </li>
    </ul>

    <div>
      <div class="flex items-center gap-2">
        <History class="size-4 text-muted-foreground" aria-hidden="true" />
        <h3 class="text-sm font-semibold text-foreground">来源记录（{{ history.total }}）</h3>
      </div>
      <p class="mt-0.5 text-xs text-muted-foreground">按采集时间从新到旧；缺字段显示未公开／待核对，不当作 0。</p>

      <p v-if="history.phase === 'loading' && history.items.length === 0" role="status" class="mt-2 flex items-center gap-2 text-sm text-muted-foreground">
        <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取来源记录…
      </p>
      <Alert v-if="historyError" variant="destructive" class="mt-2">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ historyError.title }}</AlertTitle>
          <AlertDescription>{{ historyError.detail }}</AlertDescription>
          <div v-if="isRetryable(history.error)">
            <Button variant="outline" size="sm" class="mt-2" @click="sources.loadHistory(siteId)">重试</Button>
          </div>
        </div>
      </Alert>
      <p v-else-if="history.phase === 'ready' && history.items.length === 0" class="mt-2 text-sm text-muted-foreground">
        这个站点还没有来源记录。
      </p>

      <ol v-if="history.items.length" class="mt-2 divide-y border-l-2 pl-4">
        <li v-for="item in history.items" :key="item.snapshot_id" class="py-3">
          <div class="flex flex-wrap items-center gap-2">
            <SourceLink :name="item.source_id" :url="item.url" />
            <StatusBadge v-if="item.review_required" tone="warning">待核对</StatusBadge>
          </div>
          <p class="mt-0.5 text-xs text-muted-foreground">采集于 {{ formatTimestamp(item.captured_at) }}</p>
          <dl class="mt-1 grid grid-cols-[minmax(0,9rem)_minmax(0,1fr)] gap-x-3 gap-y-1 text-xs">
            <template v-for="[key, field] in fieldEntries(item)" :key="key">
              <dt class="font-mono break-all text-muted-foreground">{{ key }}</dt>
              <dd class="break-words">{{ sourceFieldText(field) }}</dd>
            </template>
          </dl>
        </li>
      </ol>

      <div v-if="history.cursor" class="mt-2">
        <Button
          type="button"
          variant="outline"
          size="sm"
          data-action="more-history"
          :disabled="history.phase === 'loading'"
          @click="sources.loadMoreHistory()"
        >
          加载更多来源记录
        </Button>
      </div>
    </div>
  </section>
</template>
