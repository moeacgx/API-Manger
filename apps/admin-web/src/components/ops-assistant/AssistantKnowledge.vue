<script setup lang="ts">
import { computed } from 'vue'
import { LoaderCircle, RefreshCw, ShieldAlert, TriangleAlert } from '@lucide/vue'
import { KnowledgeApiError } from '@/api/knowledge-contract'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { KnowledgeEntriesState, KnowledgeHistoryState } from '@/composables/useKnowledgeHistory'
import {
  FLAG_COPY,
  SOURCE_LABEL,
  SUMMARY_LABEL,
  SUMMARY_TONE,
  formatSeconds,
} from './format'
import {
  LESSON_LABEL,
  NOT_VIEWABLE_COPY,
  REASON_LABEL,
  STATUS_LABEL,
  STATUS_TONE,
  describeKnowledgeError,
} from './knowledge-format'

// 知识条目与版本历史（只读）：仅列出本次打开后服务端返回的条目；点击条目才读取其历史。
// 首屏 through 固定为浏览边界，后续页按已展示末修订号延续；列表头 / 当前头 / 浏览边界分开展示。
// details:null 只说明“该版本详情不可查看”，不猜原因、证据或状态；本组件不提供写入、审批或回退按钮。

const props = defineProps<{
  selector: string | null
  entries: KnowledgeEntriesState
  history: KnowledgeHistoryState
}>()
const emit = defineEmits<{
  open: []
  refresh: []
  loadMore: []
  select: [entry: string]
  moreHistory: []
  retryHistory: []
}>()

const entriesErrorCopy = computed(() => describeKnowledgeError(props.entries.error))
const entriesDenied = computed(
  () => props.entries.error instanceof KnowledgeApiError && props.entries.error.kind === 'forbidden',
)
const historyErrorCopy = computed(() => describeKnowledgeError(props.history.error))
const historyBusy = computed(() => props.history.phase === 'loading')
</script>

<template>
  <section class="min-w-0 space-y-3 rounded-lg border bg-muted/30 p-4" aria-labelledby="assistant-knowledge-heading" data-testid="assistant-knowledge">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h2 id="assistant-knowledge-heading" class="text-sm font-semibold">知识条目与版本历史（只读）</h2>
      <Badge variant="neutral">只读</Badge>
    </div>
    <p class="text-xs leading-relaxed text-muted-foreground">
      仅列出本次打开后服务端返回的知识条目；点击条目才读取该条历史。条目键与显示内容不是操作参数；
      本页不写入、不审批、不回退。详情不可查看的版本不会猜测原因、证据或状态。
    </p>

    <p v-if="selector === null" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-testid="assistant-knowledge-prompt">
      请先在上方选择一个目标，再显式打开知识区。不会预取条目或历史。
    </p>

    <template v-else>
      <div class="flex flex-wrap items-center gap-2">
        <Button v-if="entries.phase === 'idle'" variant="outline" size="sm" data-testid="assistant-knowledge-open" @click="emit('open')">
          打开知识区
        </Button>
        <Button v-else variant="outline" size="sm" :disabled="entries.phase === 'loading'" data-testid="assistant-knowledge-refresh" @click="emit('refresh')">
          <RefreshCw :class="entries.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
          刷新条目
        </Button>
        <span class="font-mono text-xs break-all text-muted-foreground" data-testid="assistant-knowledge-selector">{{ selector }}</span>
      </div>

      <p v-if="entries.phase === 'loading' && !entries.loadingMore" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="assistant-knowledge-loading">
        <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取知识条目…
      </p>

      <Alert v-else-if="entries.phase === 'error'" :variant="entriesDenied ? 'destructive' : 'warning'" data-testid="assistant-knowledge-error">
        <ShieldAlert v-if="entriesDenied" class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid min-w-0 gap-1">
          <AlertTitle>{{ entriesErrorCopy.title }}</AlertTitle>
          <AlertDescription>{{ entriesErrorCopy.detail }}<template v-if="entriesDenied">登录会话没有结束。</template></AlertDescription>
          <div class="mt-2">
            <Button v-if="entriesDenied" variant="outline" size="sm" @click="emit('open')">重新打开</Button>
            <Button v-else-if="entriesErrorCopy.retryable && entries.selector !== null" variant="outline" size="sm" @click="emit('refresh')">重试</Button>
          </div>
        </div>
      </Alert>

      <template v-else-if="entries.phase === 'ready'">
        <p v-if="entries.items.length === 0" class="rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-testid="assistant-knowledge-empty">
          当前目标没有可见的知识条目；这不代表没有记录。
        </p>
        <ul v-else class="space-y-2" aria-label="知识条目">
          <li v-for="item in entries.items" :key="item.entry">
            <button
              type="button"
              class="flex min-h-11 w-full min-w-0 flex-col items-start rounded-md border bg-card px-3 py-2 text-left transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
              :class="history.entry === item.entry ? 'border-primary bg-accent text-accent-foreground' : ''"
              :aria-pressed="history.entry === item.entry ? 'true' : 'false'"
              :data-entry="item.entry"
              data-testid="assistant-knowledge-entry"
              @click="emit('select', item.entry)"
            >
              <span class="w-full font-mono text-sm break-all">{{ item.entry }}</span>
              <span class="w-full text-xs text-muted-foreground">版本头 {{ item.head }}</span>
            </button>
          </li>
        </ul>
        <div v-if="entries.next !== null && entries.items.length > 0" class="space-y-1">
          <Button variant="outline" size="sm" :disabled="entries.loadingMore" data-testid="assistant-knowledge-more" @click="emit('loadMore')">
            <LoaderCircle v-if="entries.loadingMore" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
            {{ entries.loadingMore ? '读取中…' : '读取更多条目' }}
          </Button>
          <p class="text-xs text-muted-foreground">按页读取，不会自动继续。</p>
        </div>
      </template>
    </template>

    <section v-if="history.entry !== null" class="min-w-0 space-y-3 rounded-md border bg-card p-3" aria-label="知识版本历史" data-testid="assistant-knowledge-history">
      <header class="space-y-1">
        <h3 class="text-sm font-medium">条目 <span class="font-mono break-all">{{ history.entry }}</span></h3>
        <p v-if="history.head !== null" class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground" data-testid="assistant-knowledge-headers">
          <span data-testid="assistant-knowledge-list-head">列表头 {{ history.listHead }}</span>
          <span aria-hidden="true">·</span>
          <span data-testid="assistant-knowledge-current-head">当前头 {{ history.head }}</span>
          <span aria-hidden="true">·</span>
          <span data-testid="assistant-knowledge-through">浏览边界 {{ history.through }}</span>
        </p>
        <p class="text-xs text-muted-foreground">浏览边界固定于首屏，不随新写入变化；当前头可增长。</p>
      </header>

      <Alert v-if="history.notice === 'reselect'" variant="warning" data-testid="assistant-knowledge-reselect">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid min-w-0 gap-1">
          <AlertTitle>{{ historyErrorCopy.title }}</AlertTitle>
          <AlertDescription>{{ historyErrorCopy.detail }}</AlertDescription>
          <div class="mt-2">
            <Button variant="outline" size="sm" @click="emit('refresh')">刷新条目</Button>
          </div>
        </div>
      </Alert>
      <Alert v-else-if="history.phase === 'error'" variant="warning" data-testid="assistant-knowledge-history-error">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid min-w-0 gap-1">
          <AlertTitle>{{ historyErrorCopy.title }}</AlertTitle>
          <AlertDescription>{{ historyErrorCopy.detail }}</AlertDescription>
          <div v-if="historyErrorCopy.retryable" class="mt-2">
            <Button variant="outline" size="sm" @click="emit('retryHistory')">重试</Button>
          </div>
        </div>
      </Alert>

      <p v-if="historyBusy && !history.loadingMore" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="assistant-knowledge-history-loading">
        <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
        正在读取版本历史…
      </p>

      <ol v-if="history.revisions.length > 0" class="space-y-3" aria-label="知识版本（按修订号升序）">
        <li
          v-for="rev in history.revisions"
          :key="rev.number"
          class="min-w-0 space-y-1.5 rounded-md border p-3"
          data-testid="assistant-knowledge-revision"
          :data-number="rev.number"
          :data-status="rev.details ? rev.details.change.status : 'null'"
        >
          <div class="flex flex-wrap items-center gap-2">
            <span class="text-sm font-medium">v{{ rev.number }}</span>
            <span class="text-xs text-muted-foreground">{{ formatSeconds(rev.createdAt) }}</span>
            <template v-if="rev.details">
              <Badge :variant="STATUS_TONE[rev.details.change.status]">{{ STATUS_LABEL[rev.details.change.status] }}</Badge>
              <Badge variant="neutral">{{ LESSON_LABEL[rev.details.change.lesson] }}</Badge>
              <Badge variant="neutral">{{ REASON_LABEL[rev.details.change.reason] }}</Badge>
            </template>
          </div>

          <p v-if="rev.details === null" class="text-sm text-muted-foreground" data-testid="assistant-knowledge-details-null">
            {{ NOT_VIEWABLE_COPY }}
          </p>
          <template v-else>
            <p v-if="rev.details.rollbackOf !== null" class="text-xs text-muted-foreground" data-testid="assistant-knowledge-rollback">
              回退形成：源版本 v{{ rev.details.rollbackOf }}
            </p>
            <ul v-if="rev.details.flags.length > 0" class="flex flex-wrap gap-1.5" aria-label="版本提示">
              <li v-for="flag in rev.details.flags" :key="flag" :data-flag="flag">
                <Badge variant="warning">{{ FLAG_COPY[flag].label }}</Badge>
              </li>
            </ul>
            <ul v-if="rev.details.evidence.length > 0" class="space-y-1" aria-label="版本证据">
              <li v-for="ev in rev.details.evidence" :key="ev.id" class="text-xs text-muted-foreground" data-testid="assistant-knowledge-evidence">
                {{ SOURCE_LABEL[ev.source] }} ·
                <Badge :variant="SUMMARY_TONE[ev.summary]">{{ SUMMARY_LABEL[ev.summary] }}</Badge>
                · 样本 {{ ev.coverage === null ? '未记录' : ev.coverage }}
                · 时间窗
                <template v-if="ev.window">{{ formatSeconds(ev.window.start) }} – {{ formatSeconds(ev.window.end) }}</template>
                <template v-else>未记录</template>
              </li>
            </ul>
            <p v-else class="text-xs text-muted-foreground" data-testid="assistant-knowledge-evidence-empty">该版本没有可显示的证据。</p>
            <p class="text-xs text-muted-foreground">证据版本 {{ rev.details.evidenceVersion }} · 合格引用 {{ rev.details.qualifiedRefs.length }}</p>
          </template>
        </li>
      </ol>

      <div v-if="history.hasMore" class="space-y-1">
        <Button variant="outline" size="sm" :disabled="historyBusy" data-testid="assistant-knowledge-more-history" @click="emit('moreHistory')">
          <LoaderCircle v-if="history.loadingMore" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          {{ history.loadingMore ? '读取中…' : '读取更多版本' }}
        </Button>
        <p class="text-xs text-muted-foreground">按已展示末修订号延续，不会自动继续。</p>
      </div>
    </section>
  </section>
</template>
