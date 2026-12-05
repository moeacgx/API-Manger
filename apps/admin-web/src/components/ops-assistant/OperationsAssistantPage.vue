<script setup lang="ts">
import { computed, onActivated, onDeactivated, ref, watch } from 'vue'
import { LoaderCircle, MessageSquare, Send, ShieldAlert, TriangleAlert } from '@lucide/vue'
import { isValidQuestion, MAX_QUESTION_CHARS, type ConsultationApi } from '@/api/consultation'
import type { KnowledgeApi } from '@/api/knowledge'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { useConsultation } from '@/composables/useConsultation'
import { useKnowledgeHistory } from '@/composables/useKnowledgeHistory'
import AssistantEvidence from './AssistantEvidence.vue'
import AssistantHistory from './AssistantHistory.vue'
import AssistantKnowledge from './AssistantKnowledge.vue'
import AssistantTargetPicker from './AssistantTargetPicker.vue'
import { INTENT_LABEL, PROVIDER_COPY, describeConsultationError } from './format'

// 运营助手（只读）：先选获准的目录试测目标，再提问；答复只来自已核验的结构化证据。
// - 回合只在当前登录/目标的内存中；目标切换、离开页面（KeepAlive 停用）、退出与 401/403/409 后清除。
// - 点击示例问题只是提问，不触发任何写入；没有审批、回退或路由操作。

const props = withDefaults(
  defineProps<{ api?: ConsultationApi; autoLoad?: boolean; knowledgeApi?: KnowledgeApi }>(),
  { autoLoad: true },
)

const c = useConsultation({ api: props.api, autoLoad: props.autoLoad })
const { targets, chat } = c
// 知识条目与版本历史接在运营助手内：只读、显式打开；与咨询回合、目标选择共用当前目标 selector。
const knowledge = useKnowledgeHistory({ api: props.knowledgeApi })
const { entries: knowledgeEntries, history: knowledgeHistory } = knowledge

function openKnowledge() {
  const target = chat.value.target
  if (target !== null) void knowledge.open(target.selector)
}

const question = ref('')
const QUICK = [
  '为什么试测通过后仍要复核？',
  '最近的试测质量如何？',
  '这个范围的操作历史是什么？',
  '线上流量怎么样？',
  '我能预览路由复核建议吗？',
]

// 目标变化或被清除时，草稿与知识条目/历史一并清除，避免把旧目标的问题或条目带到新目标。
watch(
  () => chat.value.target,
  () => {
    question.value = ''
    knowledge.reset()
  },
)

let deactivatedOnce = false
onDeactivated(() => {
  deactivatedOnce = true
  c.deactivate()
  knowledge.deactivate()
  question.value = ''
})
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  void c.refresh()
})

const asking = computed(() => chat.value.phase === 'asking')
const valid = computed(() => isValidQuestion(question.value))
const count = computed(() => [...question.value].length)
const shown = computed(() => [...chat.value.turns].reverse())
const failure = computed(() => describeConsultationError(chat.value.error))
const failed = computed(() => chat.value.phase === 'failed')

async function submit() {
  if (!valid.value || asking.value) return
  await c.ask(question.value)
  if (chat.value.phase === 'idle' && chat.value.target !== null) question.value = ''
}

function quick(text: string) {
  if (asking.value) return
  question.value = text
  void submit()
}

function retry() {
  const pending = chat.value.pending
  if (pending !== null && !asking.value) void c.ask(pending)
}
</script>

<template>
  <div class="space-y-6" data-testid="ops-assistant">
    <div class="flex items-start gap-3 rounded-lg border bg-card px-4 py-3">
      <MessageSquare class="mt-0.5 size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
      <div class="min-w-0 flex-1 text-sm">
        <p class="font-medium">运营助手（只读）</p>
        <p class="mt-0.5 text-[11px] text-muted-foreground">
          先选一个获准的目录试测目标，再提问。答复只来自已核验的结构化证据，并附引用、时间窗与样本数。
        </p>
        <details class="mt-1">
          <summary class="cursor-pointer text-[11px] text-muted-foreground hover:text-foreground">能力边界与数据留存</summary>
          <p class="mt-1 text-[11px] leading-5 text-muted-foreground">
            目前仅支持已登记的目录试测：真实流量、已对账财务与下游操作历史尚未接入，本页不会预览或执行任何业务操作。
            问题只用于本次解释，不保存；离开页面、切换目标或退出登录后问答会清除。
            选择目标后可显式打开知识条目与版本历史（只读），且不写入、不审批、不回退。
          </p>
        </details>
      </div>
    </div>

    <div class="grid gap-6 md:grid-cols-[18rem_minmax(0,1fr)] md:items-start">
      <!-- 主：左侧获准目标；从：右侧当前目标的对话。选择前不展示输入框，也不自动发问。 -->
      <div class="min-w-0 space-y-2" data-testid="assistant-master">
        <AssistantTargetPicker
          :state="targets"
          :selected="chat.target"
          @select="c.select($event)"
          @load-more="c.loadMore()"
          @refresh="c.refresh()"
        />
        <p class="text-[11px] text-muted-foreground" data-testid="assistant-target-count">
          已读取 {{ targets.items.length }} 个获准目标{{ targets.next !== null ? ' · 仍有续查位置' : '' }}
        </p>
      </div>

      <section
        class="min-w-0 space-y-4"
        aria-labelledby="assistant-chat-heading"
        data-testid="assistant-detail"
      >
        <div class="flex flex-wrap items-baseline justify-between gap-2">
          <h2 id="assistant-chat-heading" class="text-sm font-semibold">向当前目标提问</h2>
          <span class="text-[11px] text-muted-foreground">只读 · 回合只留在本页内存</span>
        </div>

        <Alert v-if="chat.notice === 'reselect'" variant="warning" data-testid="assistant-reselect">
          <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid min-w-0 gap-1">
            <AlertTitle>{{ failure.title }}</AlertTitle>
            <AlertDescription>{{ failure.detail }}</AlertDescription>
          </div>
        </Alert>
        <Alert v-else-if="chat.notice === 'denied'" variant="destructive" data-testid="assistant-denied">
          <ShieldAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid min-w-0 gap-1">
            <AlertTitle>{{ failure.title }}</AlertTitle>
            <AlertDescription>{{ failure.detail }}登录会话没有结束。</AlertDescription>
          </div>
        </Alert>
        <p v-else-if="chat.target === null" class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="assistant-select-prompt">
          请先在左侧选择一个目标。只有被选中的目标才可提问；不会预取，也不会自动提问。
        </p>

        <template v-if="chat.target">
          <p class="rounded-md border bg-card p-3 text-xs leading-relaxed text-muted-foreground" data-testid="assistant-context">
            当前上下文：目录试测登记 · 业务版本 {{ chat.target.businessVersion }}
            <span class="block font-mono break-all">{{ chat.target.selector }}</span>
          </p>

          <form class="space-y-2" @submit.prevent="submit">
            <Label for="assistant-question">问题（只用于本次解释，不保存）</Label>
            <Textarea
              id="assistant-question"
              v-model="question"
              class="min-h-20 font-sans text-sm"
              :disabled="asking"
              aria-describedby="assistant-question-hint"
              @keydown.ctrl.enter.prevent="submit"
              @keydown.meta.enter.prevent="submit"
            />
            <p id="assistant-question-hint" class="text-xs text-muted-foreground">
              {{ count }} / {{ MAX_QUESTION_CHARS }} 字符 · Ctrl/⌘ + Enter 提交
              <span v-if="question.length > 0 && !valid" class="text-warning">
                · 问题需非空、不超过 {{ MAX_QUESTION_CHARS }} 字符/1024 字节且不含控制字符。
              </span>
            </p>
            <div class="flex flex-wrap items-center gap-2">
              <Button type="submit" :disabled="!valid || asking" data-testid="assistant-submit">
                <LoaderCircle v-if="asking" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
                <Send v-else aria-hidden="true" />
                查看解释
              </Button>
            </div>
            <div class="flex flex-wrap gap-2" role="group" aria-label="示例问题">
              <Button v-for="text in QUICK" :key="text" type="button" variant="outline" size="sm" :disabled="asking" @click="quick(text)">{{ text }}</Button>
            </div>
          </form>

          <p v-if="asking" role="status" class="flex items-center gap-2 rounded-md border border-dashed p-3 text-sm text-muted-foreground" data-testid="assistant-asking">
            <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
            正在核验证据并生成解释…
          </p>

          <Alert v-if="failed" variant="warning" data-testid="assistant-error">
            <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
            <div class="grid min-w-0 gap-1">
              <AlertTitle>{{ failure.title }}</AlertTitle>
              <AlertDescription>
                {{ failure.detail }}这次没有得到答复，下方只保留之前已成功的问答。
              </AlertDescription>
              <div v-if="failure.retryable && chat.pending !== null" class="mt-2">
                <Button variant="outline" size="sm" @click="retry">重新提问</Button>
              </div>
            </div>
          </Alert>

          <p
            v-if="!asking && !failed && shown.length === 0"
            class="rounded-md border border-dashed p-3 text-sm text-muted-foreground"
            data-testid="assistant-empty"
          >
            还没有提问。输入问题或点上方示例问题开始；不会因为选择目标而自动发问。
          </p>

          <ol v-if="shown.length > 0" class="space-y-4" aria-label="本次问答（仅在当前页面内存中，最近的在上）" data-testid="assistant-turns">
            <li v-for="turn in shown" :key="turn.id" class="min-w-0 space-y-3 rounded-lg border p-4" data-testid="assistant-turn">
              <p class="text-sm"><span class="block text-xs text-muted-foreground">问题</span>{{ turn.question }}</p>
              <div class="flex flex-wrap items-center gap-2">
                <Badge :variant="turn.result.status === 'explained' ? 'success' : 'warning'">
                  {{ turn.result.status === 'explained' ? '已解释' : '待人工复核' }}
                </Badge>
                <Badge>{{ INTENT_LABEL[turn.result.intent] }}</Badge>
              </div>
              <p class="text-sm leading-relaxed" data-testid="assistant-explanation">{{ turn.result.explanation }}</p>
              <p v-if="turn.result.providerFailure" class="text-xs leading-relaxed text-muted-foreground" data-testid="assistant-provider">
                {{ PROVIDER_COPY[turn.result.providerFailure] }}
              </p>
              <AssistantEvidence :result="turn.result" />
              <AssistantHistory :history="turn.result.history" />
            </li>
          </ol>
        </template>
      </section>
    </div>

    <AssistantKnowledge
      :selector="chat.target?.selector ?? null"
      :entries="knowledgeEntries"
      :history="knowledgeHistory"
      @open="openKnowledge"
      @refresh="knowledge.refreshEntries()"
      @load-more="knowledge.loadMoreEntries()"
      @select="knowledge.selectEntry($event)"
      @more-history="knowledge.loadMoreHistory()"
      @retry-history="knowledge.retryHistory()"
    />
  </div>
</template>
