<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import {
  ClipboardList,
  KeyRound,
  ListChecks,
  LoaderCircle,
  Plus,
  ShieldCheck,
  TriangleAlert,
  X,
} from '@lucide/vue'
import type { CreateRuleInput, IntakeApi, IntakeRule } from '@/api/intake'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useCatalog } from '@/composables/useCatalog'
import { useIntake, type IntakeTab } from '@/composables/useIntake'
import { describeIntakeError } from '@/lib/intake-error'
import IntakeExecutionPanel from './IntakeExecutionPanel.vue'
import IntakeQueueFilters from './IntakeQueueFilters.vue'
import IntakeQueueTable from './IntakeQueueTable.vue'
import IntakeRulesPanel from './IntakeRulesPanel.vue'
import RuleEditorDialog from './RuleEditorDialog.vue'
import RulePreviewDialog from './RulePreviewDialog.vue'

// 入库页自带令牌输入：与目录页一样只保存在本页内存，两个页面互不共享。
// api 仅供组件测试注入；生产里始终使用同源客户端。
const props = defineProps<{ api?: IntakeApi; token?: string }>()

// 规则需要稳定标签与用途分类，复用目录的只读查询。
const catalog = useCatalog({ autoLoad: false })

const categoryOf = (tagKey: string) =>
  catalog.tags.value.items.find((tag) => tag.key === tagKey)?.category_key ?? null

const intake = useIntake({
  api: props.api,
  initialToken: props.token,
  categoryOf,
})

const {
  view,
  hasToken,
  rules,
  jobs,
  preview,
  jobDetail,
  detailLoadingId,
  detailError,
  notice,
  mutating,
  rulesByPurpose,
  queueSites,
  hasQueueFilters,
  setToken,
  clearToken,
  setTab,
  setPurpose,
  setRuleFilter,
  setSiteFilter,
  setStatusFilter,
  setSourceFilter,
  clearQueueFilters,
  setPage,
  reload,
  openPreview,
  closePreview,
  setPreviewPage,
  loadJob,
  createRule,
  saveRule,
  toggleRule,
  enqueueAttempt,
  sendEnqueue,
  replayEnqueue,
  startNewReview,
  dismissEnqueueAttempt,
  execution,
  setExecutionPage,
  retryExecutionItems,
  resumeExecutionPolling,
  pauseExecutionPolling,
  closeExecution,
  dismissNotice,
} = intake

const tokenDraft = ref('')
const editingToken = ref(false)
const editorOpen = ref(false)
const editingRule = ref<IntakeRule | null>(null)
const editorError = ref<string | null>(null)
const confirmRule = ref<IntakeRule | null>(null)
/** 展开的任务；收起时保留已载入的证据，不重复请求。 */
const expandedId = ref<string | null>(null)

const tagOptions = computed(() =>
  catalog.tags.value.items.filter((tag) => tag.active).map((tag) => ({ key: tag.key, name: tag.name })),
)

function applyToken() {
  const value = tokenDraft.value.trim()
  if (!value) return
  setToken(value)
  catalog.setToken(value)
  tokenDraft.value = ''
  editingToken.value = false
}

function onTab(value: string | number) {
  if (typeof value === 'string') setTab(value as IntakeTab)
}

function openCreate() {
  editingRule.value = null
  editorError.value = null
  editorOpen.value = true
}

function openEdit(rule: IntakeRule) {
  editingRule.value = rule
  editorError.value = null
  editorOpen.value = true
}

async function submitEditor(payload: { input: CreateRuleInput; expectedVersion: number | null }) {
  editorError.value = null
  const result =
    payload.expectedVersion === null || editingRule.value === null
      ? await createRule(payload.input)
      : await saveRule(editingRule.value.id, payload.expectedVersion, {
          ...payload.input,
          // 新建表单没有启用开关；编辑时由列表的启停操作单独处理。
          enabled: editingRule.value.enabled,
        })
  if (result.ok) {
    editorOpen.value = false
    editingRule.value = null
    return
  }
  editorError.value = describeIntakeError(result.error).detail
}

async function submitToggle(rule: IntakeRule) {
  await toggleRule(rule)
}

/** 同一规则版本已有的回执；关闭对话框后重开也仍然可见。 */
const confirmAttempt = computed(() => {
  const rule = confirmRule.value
  const attempt = enqueueAttempt.value
  if (!rule || !attempt) return null
  return attempt.ruleId === rule.id && attempt.ruleVersion === rule.version ? attempt : null
})

const confirmPhase = computed(() => confirmAttempt.value?.phase ?? 'idle')

const confirmErrorCopy = computed(() => {
  const error = confirmAttempt.value?.error
  return error ? describeIntakeError(error) : null
})

function openConfirm(rule: IntakeRule) {
  confirmRule.value = rule
}

const focusPending = ref(false)

/**
 * 可聚焦跳转：切到队列后等面板真正挂载（页签内容解除 hidden）再聚焦标题。
 * 用 post flush 的 watch 而不是固定拍数，避免时序依赖。
 */
function tryFocusExecution() {
  if (!focusPending.value || view.value.tab !== 'queue') return
  const title = document.getElementById('execution-title')
  if (!title) return
  title.focus()
  focusPending.value = false
}

watch(
  [() => view.value.tab, () => execution.value?.execution.id, () => execution.value?.items.phase],
  tryFocusExecution,
  { flush: 'post' },
)

async function focusExecutionProgress() {
  focusPending.value = true
  setTab('queue')
  confirmRule.value = null
  await nextTick()
  // 对话框关闭时 Reka 会把焦点还给触发按钮；放到宏任务后再聚焦，
  // 避免被这次焦点还原覆盖。
  setTimeout(tryFocusExecution, 0)
}

async function confirmEnqueue() {
  const rule = confirmRule.value
  if (!rule || mutating.value) return
  const result = await sendEnqueue(rule)
  if (result.ok) await focusExecutionProgress()
}

/** 丢失回执后的默认恢复：用原规则 ID/版本和同一请求键查询重放。 */
async function replayReceipt() {
  const rule = confirmRule.value
  if (!rule || mutating.value) return
  const result = await replayEnqueue(rule)
  if (result.ok) await focusExecutionProgress()
}

/** 只有管理员明确要求重新复核时才换新键。 */
async function startNewReviewNow() {
  const rule = confirmRule.value
  if (!rule || mutating.value) return
  const result = await startNewReview(rule)
  if (result.ok) await focusExecutionProgress()
}

function closeConfirm() {
  const phase = confirmAttempt.value?.phase
  // 明确拒绝或已受理时丢弃回执；结果暂不明时保留，重开仍是同一请求键。
  if (phase === 'accepted' || phase === 'rejected') dismissEnqueueAttempt()
  confirmRule.value = null
}

function goToExecution() {
  void focusExecutionProgress()
}

function onToggleRow(id: string) {
  if (expandedId.value === id) {
    expandedId.value = null
    return
  }
  expandedId.value = id
  if (!jobDetail.value[id]) void loadJob(id)
}

function onRetryDetail(id: string) {
  void loadJob(id)
}
</script>

<template>
  <section aria-labelledby="intake-title" class="space-y-5">
    <div class="flex flex-wrap items-start justify-between gap-4">
      <div class="min-w-0">
        <h2 id="intake-title" class="text-lg font-semibold">渠道入库</h2>
        <p class="mt-1 max-w-3xl text-sm text-muted-foreground">
          规则按用途分类，再按目标实例浏览。预览只读；入队和执行前会复核收录、授权、上架、倍率、标签与目标冲突。
          当前只有模拟执行器，达标项显示为「模拟测试达标 · 待管理员确认」，不会自动绑定或同步。
        </p>
      </div>
      <div class="flex flex-wrap gap-2">
        <Button variant="outline" :disabled="!hasToken || mutating" @click="reload()">
          <LoaderCircle v-if="mutating" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          刷新
        </Button>
        <Button :disabled="!hasToken || mutating" @click="openCreate">
          <Plus aria-hidden="true" />
          新建规则
        </Button>
      </div>
    </div>

    <section aria-labelledby="intake-token-title" class="rounded-lg border bg-card p-4">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="min-w-0">
          <h3 id="intake-token-title" class="text-sm font-semibold">管理员访问令牌</h3>
          <p class="mt-0.5 text-xs text-muted-foreground">
            入库接口的读取同样需要鉴权。令牌只保存在本页内存，同源以 Bearer 头发送；刷新后清空。
          </p>
        </div>
        <Badge v-if="hasToken" variant="success">
          <ShieldCheck aria-hidden="true" />
          已载入
        </Badge>
        <Badge v-else variant="warning">
          <KeyRound aria-hidden="true" />
          未载入
        </Badge>
      </div>

      <form
        v-if="!hasToken || editingToken"
        class="mt-3 flex flex-wrap items-end gap-2"
        @submit.prevent="applyToken"
      >
        <div class="min-w-56 flex-1">
          <label for="intake-token" class="sr-only">管理员访问令牌</label>
          <Input
            id="intake-token"
            v-model="tokenDraft"
            type="password"
            autocomplete="off"
            spellcheck="false"
            placeholder="输入当前部署配置的管理员访问令牌"
          />
        </div>
        <Button type="submit" :disabled="!tokenDraft.trim()">载入令牌</Button>
        <Button v-if="hasToken" type="button" variant="ghost" @click="editingToken = false">取消</Button>
      </form>
      <div v-else class="mt-3 flex flex-wrap gap-2">
        <Button variant="outline" size="sm" @click="editingToken = true">更换令牌</Button>
        <Button variant="ghost" size="sm" @click="clearToken()">清除令牌</Button>
      </div>
    </section>

    <Alert v-if="notice" :variant="notice.tone === 'error' ? 'destructive' : 'default'">
      <TriangleAlert
        v-if="notice.tone !== 'success'"
        class="mt-0.5 size-5 shrink-0"
        :class="notice.tone === 'error' ? 'text-danger' : 'text-warning'"
        aria-hidden="true"
      />
      <ShieldCheck v-else class="mt-0.5 size-5 shrink-0 text-success" aria-hidden="true" />
      <div class="flex min-w-0 flex-1 items-start justify-between gap-2">
        <AlertDescription>{{ notice.text }}</AlertDescription>
        <Button variant="ghost" size="sm" aria-label="关闭提示" @click="dismissNotice()">
          <X aria-hidden="true" />
        </Button>
      </div>
    </Alert>

    <Tabs :model-value="view.tab" @update:model-value="onTab">
      <TabsList aria-label="入库视图">
        <TabsTrigger value="rules">
          <ListChecks aria-hidden="true" />
          规则与预览
        </TabsTrigger>
        <TabsTrigger value="queue">
          <ClipboardList aria-hidden="true" />
          试测队列
        </TabsTrigger>
      </TabsList>

      <TabsContent value="rules" class="mt-4">
        <IntakeRulesPanel
          :state="rules"
          :groups="rulesByPurpose"
          :purpose-key="view.purposeKey"
          :busy="mutating"
          @purpose="setPurpose"
          @preview="openPreview"
          @edit="openEdit"
          @toggle="submitToggle"
          @enqueue="openConfirm"
          @retry="reload()"
        />
      </TabsContent>

      <TabsContent value="queue" class="mt-4 space-y-3">
        <IntakeExecutionPanel
          v-if="execution"
          :view="execution"
          @retry="retryExecutionItems()"
          @pause="pauseExecutionPolling()"
          @resume="resumeExecutionPolling"
          @close="closeExecution"
          @page="execution && setExecutionPage(execution.execution.id, $event)"
        />
        <IntakeQueueFilters
          :rules="rules.items"
          :sites="queueSites"
          :rule-id="view.ruleId"
          :site-id="view.siteId"
          :status="view.status"
          :source="view.source"
          :disabled="!hasToken"
          @rule="setRuleFilter"
          @site="setSiteFilter"
          @status="setStatusFilter"
          @source="setSourceFilter"
          @clear="clearQueueFilters"
        />
        <IntakeQueueTable
          :state="jobs"
          :expanded-id="expandedId"
          :details="jobDetail"
          :detail-loading-id="detailLoadingId"
          :detail-error="detailError"
          :has-filters="hasQueueFilters"
          @toggle="onToggleRow"
          @retry="reload()"
          @retry-detail="onRetryDetail"
          @clear-filters="clearQueueFilters"
        />
        <nav
          v-if="jobs.phase === 'ready' && jobs.total > jobs.limit"
          class="flex flex-wrap items-center justify-between gap-2 text-sm"
          aria-label="队列分页"
        >
          <p class="text-muted-foreground">共 {{ jobs.total }} 条，第 {{ jobs.page }} 页</p>
          <div class="flex gap-2">
            <Button variant="outline" size="sm" :disabled="jobs.page <= 1 || mutating" @click="setPage(jobs.page - 1)">
              上一页
            </Button>
            <Button
              variant="outline"
              size="sm"
              :disabled="jobs.page * jobs.limit >= jobs.total || mutating"
              @click="setPage(jobs.page + 1)"
            >
              下一页
            </Button>
          </div>
        </nav>
      </TabsContent>
    </Tabs>

    <RulePreviewDialog
      :open="preview.phase !== 'closed'"
      :state="preview"
      @update:open="!$event && closePreview()"
      @retry="openPreview"
      @page="preview.phase === 'closed' ? undefined : setPreviewPage(preview.ruleId, $event)"
    />

    <RuleEditorDialog
      v-model:open="editorOpen"
      :rule="editingRule"
      :tag-options="tagOptions"
      :submitting="mutating"
      :error-text="editorError"
      @submit="submitEditor"
    />

    <!-- 入队是写操作：先用产品内确认框复核规则版本与范围，不使用浏览器 confirm。 -->
    <Dialog :open="confirmRule !== null" @update:open="!$event && closeConfirm()">
      <DialogContent>
        <div class="grid gap-4 p-5">
          <header class="grid gap-1">
            <DialogTitle>按规则入队</DialogTitle>
            <DialogDescription>
              会为当前规则版本下、通过执行前复核的模型各创建一条独立任务。
              同一规则版本、线路和方案重复提交不会新建任务。
            </DialogDescription>
          </header>
          <div v-if="confirmRule" class="rounded-md border bg-muted/40 p-3 text-sm">
            <p class="font-medium">{{ confirmRule.name }} · v{{ confirmRule.version }}</p>
            <p class="text-xs text-muted-foreground">
              目标 {{ confirmRule.target.instance_id
              }}<span v-if="confirmRule.target.group_id"> / {{ confirmRule.target.group_id }}</span>
              · 方案 {{ confirmRule.plan.key }} v{{ confirmRule.plan.version }}
            </p>
          </div>

          <p
            v-if="confirmPhase === 'sending'"
            role="status"
            class="flex items-center gap-2 text-sm text-muted-foreground"
          >
            <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
            正在提交，等待受理回执…
          </p>

          <!-- 结果暂不明：不能断言未创建执行，默认恢复是同键查询重放。 -->
          <div
            v-else-if="confirmPhase === 'unknown'"
            class="rounded-md border border-warning/40 bg-warning-soft p-3 text-sm"
          >
            <p class="font-medium">暂未收到回执</p>
            <p class="mt-1 text-xs leading-relaxed">
              执行可能已被受理。请先用同一请求键查询重放；不要直接换新键，否则可能产生第二次执行。
            </p>
            <p v-if="confirmErrorCopy" class="mt-1 text-xs text-muted-foreground">
              {{ confirmErrorCopy.detail }}
            </p>
          </div>

          <div
            v-else-if="confirmPhase === 'rejected'"
            class="rounded-md border border-danger/40 bg-danger-soft p-3 text-sm"
          >
            <p class="font-medium">{{ confirmErrorCopy?.title }}</p>
            <p class="mt-1 text-xs leading-relaxed">{{ confirmErrorCopy?.detail }}</p>
            <p class="mt-1 text-xs text-muted-foreground">这是服务端的确定拒绝，没有创建执行。</p>
          </div>

          <div
            v-else-if="confirmPhase === 'accepted'"
            class="rounded-md border border-success/40 bg-success-soft p-3 text-sm"
          >
            <p class="font-medium">已受理，执行进度可在试测队列查看</p>
            <p class="mt-1 text-xs leading-relaxed">
              执行完成只表示遍历完范围，不代表模型通过；达标仍是待管理员确认。
            </p>
          </div>

          <footer class="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" type="button" @click="closeConfirm">关闭</Button>

            <template v-if="confirmPhase === 'unknown'">
              <Button variant="ghost" type="button" :disabled="mutating" @click="startNewReviewNow">
                发起新的复核
              </Button>
              <Button type="button" :disabled="mutating" @click="replayReceipt">
                <LoaderCircle v-if="mutating" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
                查询重放
              </Button>
            </template>

            <template v-else-if="confirmPhase === 'rejected'">
              <Button variant="outline" type="button" :disabled="mutating" @click="startNewReviewNow">
                发起新的复核
              </Button>
            </template>

            <template v-else-if="confirmPhase === 'accepted'">
              <Button variant="ghost" type="button" :disabled="mutating" @click="startNewReviewNow">
                发起新的复核
              </Button>
              <Button type="button" @click="goToExecution">查看执行进度</Button>
            </template>

            <Button
              v-else-if="confirmPhase === 'idle'"
              type="button"
              :disabled="mutating"
              @click="confirmEnqueue"
            >
              确认入队
            </Button>
          </footer>
        </div>
      </DialogContent>
    </Dialog>
  </section>
</template>
