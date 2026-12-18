<script setup lang="ts">
import { computed, nextTick, onActivated, onDeactivated, ref, watch } from 'vue'
import {
  ArrowUp,
  Crosshair,
  LoaderCircle,
  MessageSquare,
  ShieldAlert,
  TriangleAlert,
  X,
} from '@lucide/vue'
import { isValidQuestion, MAX_QUESTION_CHARS, type ConsultationApi } from '@/api/consultation'
import type { TargetChoice } from '@/api/consultation-contract'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Textarea } from '@/components/ui/textarea'
import { consultationQuestionForRequest, useConsultation } from '@/composables/useConsultation'
import AssistantEvidence from './AssistantEvidence.vue'
import AssistantHistory from './AssistantHistory.vue'
import AssistantTargetPicker from './AssistantTargetPicker.vue'
import { FLAG_COPY, INTENT_LABEL, PROVIDER_COPY, describeConsultationError } from './format'

// 运营助手聊天（只读）：进入即有输入框，提问时才需要一个获准的目录试测目标；答复只来自已核验的结构化证据。
// - 目标选择器收进输入框旁的目标图标，点击才呈现；选目标只是选择，绝不自动发问。
// - 提交时没有目标：本页恰好只有一个获准目标且没有续页，才在用户明确发送时使用这个精确目标；
//   否则打开选择器并保留草稿。撤权或版本变化（403/409）后必须显式重新选择，即使刷新后只剩一个目标，也不自动降级或重试。
// - 回合只在当前登录/目标的内存中；目标切换、离开页面（KeepAlive 停用）、退出与 401/403/409 后清除。
// - 没有审批、回退或路由操作；聊天本身不写入任何东西。

const props = withDefaults(defineProps<{ api?: ConsultationApi; autoLoad?: boolean; defaultModel?: string | null }>(), {
  autoLoad: true,
  defaultModel: null,
})

const c = useConsultation({ api: props.api, autoLoad: props.autoLoad })
const { targets, chat } = c

const question = ref('')
const shortcuts = [
  { label: '试测质量', text: '最近的模型试测表现如何？' },
  { label: '异常分析', text: '最近哪些试测失败了，主要原因是什么？' },
  { label: '复核建议', text: '根据现有试测结果，哪些情况需要人工复核？' },
]
function fillQuestion(text: string) {
  question.value = text
  void nextTick(() => document.getElementById('assistant-question')?.focus())
}
const pickerOpen = ref(false)
const needTarget = ref(false)
const messages = ref<HTMLElement | null>(null)

// 目标从无到有只是“选择”，初始草稿保留；已有目标被切换或清除时，旧目标的草稿一并清除。
watch(
  () => chat.value.target,
  (_next, previous) => {
    if (previous !== null) question.value = ''
    needTarget.value = false
  },
)

let deactivatedOnce = false
onDeactivated(() => {
  deactivatedOnce = true
  pickerOpen.value = false
  needTarget.value = false
  c.deactivate()
  question.value = ''
})
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  void c.refresh()
})

const asking = computed(() => chat.value.phase === 'asking')
const failed = computed(() => chat.value.phase === 'failed')
const valid = computed(() => isValidQuestion(consultationQuestionForRequest(question.value)))
const invalidHint = computed(() => question.value.length > 0 && !valid.value)
const failure = computed(() => describeConsultationError(chat.value.error))
const turns = computed(() => chat.value.turns)
const empty = computed(() => turns.value.length === 0 && !asking.value && !failed.value)

/** 只有本页恰好一个获准目标、已读完且没有续页时，才可用它作为“明确发送”的精确目标。 */
function soleTarget(): TargetChoice | null {
  const state = targets.value
  if (state.phase !== 'ready' || state.next !== null || state.items.length !== 1) return null
  return state.items[0] ?? null
}

function askForTarget() {
  needTarget.value = true
  pickerOpen.value = true
}

async function submit() {
  if (!valid.value || asking.value) return
  if (chat.value.target === null) {
    // 只有首次正常聊天才可代选唯一目标；撤权或版本变化（有提示）后必须显式选择。
    if (chat.value.notice !== null) return askForTarget()
    const only = soleTarget()
    if (only === null) return askForTarget()
    c.select(only)
    if (chat.value.target === null) return askForTarget()
  }
  const sent = question.value
  // 只清掉刚发出的那份草稿；等待期间用户新写的内容保留。
  if (await c.ask(sent) && question.value === sent) question.value = ''
}

function onEnter(event: KeyboardEvent) {
  // 中文等输入法组合期间的 Enter 只是确认候选字，不发送；Shift+Enter 换行。
  if (event.isComposing || event.keyCode === 229 || event.shiftKey) return
  event.preventDefault()
  void submit()
}

function onSelect(target: TargetChoice) {
  c.select(target)
  pickerOpen.value = false
  needTarget.value = false
  void nextTick(() => document.getElementById('assistant-question')?.focus())
}

function retry() {
  const pending = chat.value.pending
  if (pending === null || asking.value) return
  void c.ask(pending).then((answered) => {
    if (answered && question.value === pending) question.value = ''
  })
}

// 新回复或等待中的问题出现后，把最新一条滚到可见位置（输入框是粘底的，不会被盖住）。
watch(
  () => [turns.value.length, chat.value.phase] as const,
  async () => {
    await nextTick()
    const tail = messages.value?.querySelector<HTMLElement>('[data-tail]')
    if (!tail || typeof tail.scrollIntoView !== 'function') return
    const reduce = typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches
    tail.scrollIntoView({ block: 'start', behavior: reduce ? 'auto' : 'smooth' })
  },
)
</script>

<template>
  <div
    class="flex min-h-[calc(100dvh-12rem)] flex-col"
    data-testid="ops-assistant"
    data-section="assistant-chat"
  >
    <div
      ref="messages"
      class="mx-auto flex w-full max-w-3xl flex-1 flex-col gap-6 pt-12 pb-6"
      aria-live="polite"
      data-testid="assistant-messages"
    >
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

      <div
        v-if="empty"
        class="flex flex-1 flex-col items-center justify-center gap-3 text-muted-foreground"
        data-testid="assistant-empty"
      >
        <MessageSquare class="size-10" aria-hidden="true" />
        <p class="text-sm">开始与运营助手对话</p>
        <div v-if="!question" class="flex flex-wrap justify-center gap-2" role="group" aria-label="快捷提问">
          <Button v-for="item in shortcuts" :key="item.label" type="button" size="sm" variant="outline"
            @click="fillQuestion(item.text)">{{ item.label }}</Button>
        </div>
      </div>

      <ol
        v-if="turns.length > 0"
        class="space-y-8"
        aria-label="本次问答（仅在当前页面内存中，从旧到新）"
        data-testid="assistant-turns"
      >
        <li
          v-for="(turn, index) in turns"
          :key="turn.id"
          class="min-w-0 scroll-mt-28 space-y-3"
          :data-tail="index === turns.length - 1 && !asking && !failed ? '' : undefined"
          data-testid="assistant-turn"
        >
          <p class="ml-auto w-fit max-w-[85%] rounded-2xl bg-muted px-4 py-2 text-sm break-words whitespace-pre-wrap" data-testid="assistant-question-bubble">
            {{ turn.question }}
          </p>
          <div class="min-w-0 space-y-2">
            <p class="text-sm leading-relaxed" data-testid="assistant-explanation">{{ turn.result.explanation }}</p>
            <div
              v-if="turn.result.modelExplanation"
              class="rounded-lg border-l-2 border-primary/40 bg-muted/40 px-3 py-2"
              data-testid="assistant-model-explanation"
            >
              <p class="mb-1 text-[11px] text-muted-foreground">模型补充说明 · 不是系统证据，不会触发任何操作</p>
              <p class="text-sm leading-relaxed break-words whitespace-pre-wrap">{{ turn.result.modelExplanation }}</p>
            </div>
            <div v-if="turn.result.status !== 'explained' || turn.result.flags.length > 0" class="flex flex-wrap items-center gap-1.5">
              <Badge v-if="turn.result.status !== 'explained'" variant="warning">待人工复核</Badge>
              <Badge v-for="flag in turn.result.flags" :key="flag" variant="warning">{{ FLAG_COPY[flag].label }}</Badge>
            </div>
            <details class="group rounded-lg border bg-card/60 px-3 py-2" data-testid="assistant-details">
              <summary class="cursor-pointer text-xs text-muted-foreground hover:text-foreground">查看证据与记录</summary>
              <div class="mt-3 space-y-3">
                <div class="flex flex-wrap items-center gap-1.5">
                  <Badge v-if="turn.result.status === 'explained'" variant="success">已解释</Badge>
                  <Badge>{{ INTENT_LABEL[turn.result.intent] }}</Badge>
                </div>
                <p v-if="turn.result.providerFailure" class="text-xs leading-relaxed text-muted-foreground" data-testid="assistant-provider">
                  {{ PROVIDER_COPY[turn.result.providerFailure] }}
                </p>
                <AssistantEvidence :result="turn.result" />
                <AssistantHistory :history="turn.result.history" />
              </div>
            </details>
          </div>
        </li>
      </ol>

      <div v-if="asking" class="min-w-0 scroll-mt-28 space-y-3" data-tail data-testid="assistant-pending">
        <p v-if="chat.pending" class="ml-auto w-fit max-w-[85%] rounded-2xl bg-muted px-4 py-2 text-sm break-words whitespace-pre-wrap">
          {{ chat.pending }}
        </p>
        <p role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="assistant-asking">
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在核验证据并生成解释…
        </p>
      </div>

      <Alert v-if="failed" class="scroll-mt-28" variant="warning" data-tail data-testid="assistant-error">
        <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid min-w-0 gap-1">
          <AlertTitle>{{ failure.title }}</AlertTitle>
          <AlertDescription>
            {{ failure.detail }}这次没有得到答复，上方只保留之前已成功的问答。
          </AlertDescription>
          <div v-if="failure.retryable && chat.pending !== null" class="mt-2">
            <Button variant="outline" size="sm" @click="retry">重新提问</Button>
          </div>
        </div>
      </Alert>
    </div>

    <form
      class="sticky bottom-0 z-10 mx-auto w-full max-w-3xl space-y-1.5 bg-background pt-2 pb-4"
      data-testid="assistant-composer"
      @submit.prevent="submit"
    >
      <p v-if="needTarget" role="status" class="px-1 text-xs text-warning" data-testid="assistant-need-target">
        发送前请先点输入框左侧的目标图标选择目标；草稿已保留，选择后不会自动发送。
      </p>
      <div
        class="flex items-end gap-1 rounded-2xl border bg-card p-1.5 shadow-sm focus-within:outline-2 focus-within:outline-offset-2 focus-within:outline-ring"
      >
        <Button
          type="button"
          variant="ghost"
          size="sm"
          class="relative w-9 rounded-full px-0 text-muted-foreground pointer-coarse:min-h-11 pointer-coarse:w-11"
          :aria-label="chat.target ? '更换目标' : '选择目标'"
          :title="chat.target ? '更换目标' : '选择目标'"
          aria-haspopup="dialog"
          data-testid="assistant-target-button"
          @click="pickerOpen = true"
        >
          <Crosshair aria-hidden="true" />
          <span
            v-if="chat.target"
            class="absolute top-1.5 right-1.5 size-2 rounded-full bg-primary"
            aria-hidden="true"
          />
        </Button>
        <Textarea
          id="assistant-question"
          v-model="question"
          rows="1"
          class="field-sizing-content max-h-40 min-h-9 flex-1 resize-none border-0 bg-transparent px-2 py-1.5 font-sans text-sm shadow-none focus-visible:outline-0"
          placeholder="向运营助手提问"
          aria-label="向运营助手提问"
          :aria-describedby="invalidHint ? 'assistant-question-hint' : undefined"
          @keydown.enter="onEnter"
        />
        <Badge
          v-if="props.defaultModel"
          variant="neutral"
          class="mb-2 max-w-40 shrink-0 truncate"
          :title="props.defaultModel"
          data-testid="assistant-default-model"
        >
          {{ props.defaultModel }}
        </Badge>
        <Button
          type="submit"
          size="sm"
          class="w-9 rounded-full px-0 pointer-coarse:min-h-11 pointer-coarse:w-11"
          aria-label="发送"
          title="发送"
          :disabled="!valid || asking"
          data-testid="assistant-submit"
        >
          <LoaderCircle v-if="asking" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          <ArrowUp v-else aria-hidden="true" />
        </Button>
      </div>
      <p v-if="invalidHint" id="assistant-question-hint" class="px-1 text-xs text-warning">
        问题需非空、不超过 {{ MAX_QUESTION_CHARS }} 字符/1024 字节且不含控制字符。
      </p>
    </form>

    <Dialog :open="pickerOpen" @update:open="pickerOpen = $event">
      <DialogContent class="w-[min(94vw,32rem)]" data-testid="assistant-target-dialog">
        <div class="flex items-start justify-between gap-3 border-b px-5 py-4">
          <div class="min-w-0">
            <DialogTitle>选择目标</DialogTitle>
            <DialogDescription class="mt-1">选择只是指定提问范围，不会自动发问。</DialogDescription>
          </div>
          <DialogClose as-child>
            <Button type="button" variant="ghost" size="sm" class="w-9 px-0 pointer-coarse:min-h-11 pointer-coarse:w-11" aria-label="关闭" title="关闭">
              <X aria-hidden="true" />
            </Button>
          </DialogClose>
        </div>
        <div class="min-w-0 space-y-2 px-5 py-4" data-testid="assistant-master">
          <AssistantTargetPicker
            :state="targets"
            :selected="chat.target"
            @select="onSelect"
            @load-more="c.loadMore()"
            @refresh="c.refresh()"
          />
          <p class="text-[11px] text-muted-foreground" data-testid="assistant-target-count">
            已读取 {{ targets.items.length }} 个获准目标{{ targets.next !== null ? ' · 仍有续查位置' : '' }}
          </p>
        </div>
      </DialogContent>
    </Dialog>
  </div>
</template>
