<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import {
  CheckCircle2,
  CircleHelp,
  FileJson,
  LoaderCircle,
  RefreshCw,
  ShieldCheck,
  TriangleAlert,
  Upload,
} from '@lucide/vue'
import { CatalogApiError } from '@/api/catalog'
import type { DiscoverySource, SourceKind, SourceReceipt } from '@/api/sources'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import type { useSourceImport } from '@/composables/useSourceImport'
import { describeCatalogError } from '@/lib/catalog-error'
import { formatTimestamp } from '@/lib/catalog-format'
import {
  MAX_IMPORT_BYTES,
  formatImportBytes,
  importTemplate,
  receiptMatchesOperation,
} from '@/lib/discovery-import'
import { receiptStatusCopy } from '@/lib/discovery-format'
import StatusBadge from './StatusBadge.vue'

// 已获准结构化 JSON 导入：只对启用的 administrator_import 来源开放。
// 200 只是回执；只有本次来源/操作号匹配的 success 回执才是成功。
// 结果未知先读回执，之后才允许同一操作号同一请求体显式重放；
// 409 先读回执，再修改 operation_id。绝不自动重发，也不把导入当授权/收录/同步。
const props = defineProps<{
  open: boolean
  source: DiscoverySource
  importer: ReturnType<typeof useSourceImport>
  /** 读取回执后同步来源面板的 latest / last_success。 */
  refreshReceipts: (sourceId: string) => void | Promise<void>
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  imported: []
}>()

const KIND_LABEL: Record<SourceKind, string> = {
  price_ai: 'PriceAI 导出',
  veridrop: 'Veridrop 导出',
  original_new_api: '原站 New API',
  administrator: '管理员资料',
}

const state = computed(() => props.importer.state.value)
const canSubmit = computed(() => props.importer.canSubmit.value)
const canReplay = computed(() => props.importer.canReplay.value)
const validation = computed(() => state.value.validation)
const summary = computed(() => validation.value?.summary ?? null)
const result = computed(() => state.value.result)
const submitted = computed(() => state.value.submitted)
const busy = computed(() => state.value.busy)

const fileInput = ref<HTMLInputElement | null>(null)
const fileError = ref<string | null>(null)
/** 每次实际文件选择、手工编辑、示例、关闭、换来源或卸载都会递增。 */
let fileSelection = 0

function invalidateFileRead() {
  fileSelection++
}

const text = computed({
  get: () => state.value.text,
  set: (value: string) => {
    invalidateFileRead()
    fileError.value = null
    props.importer.setText(value)
  },
})

const blockReason = computed<string | null>(() => {
  if (props.source.acquisition !== 'administrator_import') {
    return '该来源只提供固定路径刷新；结构化导入是另一条入口。'
  }
  if (!props.source.enabled) return '来源未启用；启用后才能提交结构化导入。'
  if (!props.source.permission_configured) return '来源许可未登记或已过期；补齐许可后才能提交。'
  return null
})

const disabledReason = computed<string | null>(() => {
  if (blockReason.value) return blockReason.value
  const current = state.value
  if (current.busy) return '正在提交；请等待回执。'
  if (current.reading) return '正在读取回执；读取完成后才能提交或重放。'
  if (current.result?.kind === 'unknown') {
    return '结果未知：先成功读取回执；不能用新操作号绕过，也不能自动重发。'
  }
  if (current.result?.kind === 'conflict' && !props.importer.conflictResolved.value) {
    return '幂等冲突：先成功读取回执；确认后修改 operation_id 才能重新提交。'
  }
  if (!validation.value || !validation.value.ok) return '修正校验问题后才能提交。'
  return null
})

const receipt = computed<SourceReceipt | null>(() =>
  result.value?.kind === 'receipt' ? result.value.receipt : null,
)

/** 只有通过校验、且来源/操作号/类型都与本次提交一致的成功回执才是成功证据。 */
const provesSuccess = computed(() => {
  const value = receipt.value
  const sent = submitted.value
  return (
    value !== null &&
    value.status === 'success' &&
    sent !== null &&
    value.source_kind === props.source.kind &&
    receiptMatchesOperation(value, sent.sourceId, sent.operationId)
  )
})

const receiptCopy = computed(() =>
  receipt.value ? receiptStatusCopy(receipt.value.status) : null,
)

const failureCopy = computed(() => {
  if (!result.value || result.value.kind === 'receipt') return null
  return describeCatalogError(result.value.error)
})

const isUnknown = computed(() => result.value?.kind === 'unknown')

/** POST 的成功响应不合格：按未知处理，不能显示为成功。 */
const isResponseInvalid = computed(
  () => result.value?.kind === 'unknown' && result.value.responseInvalid === true,
)

const receipts = computed(() => state.value.receipts)

watch(
  () => [props.open, props.source.id] as const,
  ([open, id], previous) => {
    const previousId = previous?.[1]
    if (previousId !== undefined && previousId !== id) {
      // 换来源会让挂起读取失效，迟到的兑现或拒绝都不能写入新来源。
      invalidateFileRead()
      fileError.value = null
    }
    if (!open) {
      // 关闭后重新打开同一来源也不能让旧读取回填草稿。
      invalidateFileRead()
      fileError.value = null
      return
    }
    if (props.importer.state.value.sourceId !== id) {
      props.importer.selectSource(id, props.source.kind)
    }
    fileError.value = null
  },
  { immediate: true },
)

function isThisOperation(value: SourceReceipt | null | undefined): boolean {
  const sent = submitted.value
  return (
    value !== null &&
    value !== undefined &&
    sent !== null &&
    receiptMatchesOperation(value, sent.sourceId, sent.operationId)
  )
}

function receiptTime(value: SourceReceipt): string {
  return formatTimestamp(value.captured_at)
}

function isCurrentFileSelection(token: number, sourceId: string): boolean {
  return (
    token === fileSelection &&
    props.open &&
    props.source.id === sourceId &&
    props.importer.state.value.sourceId === sourceId
  )
}

async function onFile(event: Event) {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  // 每个实际选择（包括超大文件）先递增，让更早的挂起读取失效。
  const token = ++fileSelection
  fileError.value = null
  if (file.size > MAX_IMPORT_BYTES) {
    fileError.value = `文件为 ${formatImportBytes(file.size)}，超过 1 MiB；没有读取。`
    return
  }
  const targetSourceId = props.source.id
  try {
    // File.text() 按 UTF-8 解码；非法字节会变成 U+FFFD，由本地检查拦下。
    const content = await file.text()
    if (!isCurrentFileSelection(token, targetSourceId)) return
    props.importer.setText(content)
  } catch {
    if (isCurrentFileSelection(token, targetSourceId)) {
      fileError.value = '无法读取这个文件。'
    }
  }
}

onBeforeUnmount(invalidateFileRead)

function useTemplate() {
  invalidateFileRead()
  fileError.value = null
  props.importer.setText(importTemplate(props.source.kind))
}

async function refreshAfterReceipt() {
  await props.refreshReceipts(props.source.id)
  if (props.importer.outcomeIsSuccess.value) emit('imported')
}

async function onSubmit() {
  const outcome = await props.importer.submit()
  if (outcome.ok) await refreshAfterReceipt()
}

async function onReadReceipts() {
  const outcome = await props.importer.readReceipts()
  if (outcome.ok) await props.refreshReceipts(props.source.id)
}

async function onReplay() {
  const outcome = await props.importer.replaySameRequest()
  if (outcome.ok) await refreshAfterReceipt()
}

const errorDetail = (error: unknown): string => {
  if (error instanceof CatalogApiError && error.message && error.message !== error.kind) {
    return error.message
  }
  return describeCatalogError(error).detail
}
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="w-[min(96vw,46rem)]">
      <div class="grid gap-5 p-5">
        <header class="grid gap-1">
          <DialogTitle>结构化 JSON 导入</DialogTitle>
          <DialogDescription>
            只提交管理员已获准的导出资料。导入只写来源证据与回执，不授权、不收录、不进试测、不写下游。
          </DialogDescription>
          <div class="mt-1 flex flex-wrap items-center gap-1.5">
            <StatusBadge>{{ KIND_LABEL[source.kind] }}</StatusBadge>
            <StatusBadge :tone="source.enabled ? 'success' : 'neutral'">
              {{ source.enabled ? '已启用' : '已禁用' }}
            </StatusBadge>
            <StatusBadge :tone="source.permission_configured ? 'success' : 'warning'">
              {{ source.permission_configured ? '许可已登记' : '许可未登记或已过期' }}
            </StatusBadge>
            <code class="font-mono text-xs break-all">{{ source.id }}</code>
          </div>
        </header>

        <Alert v-if="blockReason" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>这个来源不能提交结构化导入</AlertTitle>
            <AlertDescription>{{ blockReason }}</AlertDescription>
          </div>
        </Alert>

        <section aria-labelledby="source-import-json-title" class="grid gap-2">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <Label id="source-import-json-title" for="source-import-json">结构化 JSON</Label>
            <div class="flex flex-wrap gap-2">
              <input
                ref="fileInput"
                type="file"
                accept="application/json,.json"
                class="sr-only"
                tabindex="-1"
                aria-hidden="true"
                @change="onFile"
              />
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-action="choose-import-file"
                :disabled="blockReason !== null || busy"
                @click="fileInput?.click()"
              >
                <Upload aria-hidden="true" />
                选择文件
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-action="import-template"
                :disabled="blockReason !== null || busy"
                @click="useTemplate"
              >
                <FileJson aria-hidden="true" />
                填入示例
              </Button>
            </div>
          </div>

          <Textarea
            id="source-import-json"
            v-model="text"
            rows="12"
            spellcheck="false"
            autocapitalize="off"
            autocomplete="off"
            data-action="import-text"
            :disabled="blockReason !== null || busy"
            :aria-describedby="'source-import-json-help'"
          />
          <div id="source-import-json-help" class="flex flex-wrap justify-between gap-2 text-xs text-muted-foreground">
            <span>UTF-8，最多 1 MiB；未知字段、凭据、验证码与二次验证信息一律不接受。</span>
            <span>{{ formatImportBytes(validation?.bytes ?? 0) }} / {{ formatImportBytes(MAX_IMPORT_BYTES) }}</span>
          </div>
        </section>

        <Alert v-if="fileError" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <AlertDescription>{{ fileError }}</AlertDescription>
        </Alert>

        <section v-if="validation" aria-labelledby="source-import-check-title" class="grid gap-2">
          <h3 id="source-import-check-title" class="text-sm font-semibold text-foreground">提交前检查</h3>

          <Alert v-if="validation.errors.length" variant="destructive">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>{{ validation.errors.length }} 处问题会阻止提交</AlertTitle>
              <AlertDescription>
                <ul class="list-disc space-y-1 pl-5">
                  <li v-for="(item, index) in validation.errors" :key="`e-${index}`">
                    <code class="break-all">{{ item.path || 'JSON' }}</code>：{{ item.message }}
                  </li>
                </ul>
              </AlertDescription>
            </div>
          </Alert>

          <Alert v-if="validation.warnings.length">
            <CircleHelp class="mt-0.5 size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>需要知道的后果</AlertTitle>
              <AlertDescription>
                <ul class="list-disc space-y-1 pl-5">
                  <li v-for="(item, index) in validation.warnings" :key="`w-${index}`">
                    <code class="break-all">{{ item.path || 'JSON' }}</code>：{{ item.message }}
                  </li>
                </ul>
              </AlertDescription>
            </div>
          </Alert>

          <dl v-if="summary" class="grid gap-2 rounded-md border p-3 text-xs sm:grid-cols-2">
            <div>
              <dt class="text-muted-foreground">操作号</dt>
              <dd class="font-mono break-all">{{ summary.operationId }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">观察时间</dt>
              <dd>{{ formatTimestamp(summary.capturedAt) }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">声明状态</dt>
              <dd>{{ receiptStatusCopy(summary.status).text }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">站点 / 模型 / 分组</dt>
              <dd>{{ summary.itemCount }} / {{ summary.modelCount }} / {{ summary.groupCount }}</dd>
            </div>
          </dl>

          <ul v-if="summary && summary.items.length" class="divide-y rounded-md border text-xs">
            <li v-for="item in summary.items" :key="item.stableId" class="grid gap-1 p-3">
              <div class="flex flex-wrap items-center gap-1.5">
                <span class="font-medium text-foreground">{{ item.name || '未命名' }}</span>
                <StatusBadge>{{ KIND_LABEL[item.kind] }}</StatusBadge>
                <StatusBadge v-if="item.ambiguous" tone="warning">歧义，只作复核证据</StatusBadge>
              </div>
              <p class="font-mono break-all text-muted-foreground">{{ item.stableId }}</p>
              <p class="break-all text-muted-foreground">
                官网：{{ item.websiteUrl ?? '未提供（服务端使用 unconfirmed.invalid 占位）' }}
              </p>
              <p class="break-all text-muted-foreground">详情：{{ item.detailUrl }}</p>
              <p class="text-muted-foreground">声明模型 {{ item.modelCount }} · 分组 {{ item.groupCount }}</p>
            </li>
          </ul>
        </section>

        <div class="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            data-action="submit-import"
            :disabled="!canSubmit || blockReason !== null"
            @click="onSubmit"
          >
            <LoaderCircle v-if="busy" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
            <ShieldCheck v-else aria-hidden="true" />
            {{ busy ? '正在提交…' : '提交导入' }}
          </Button>
          <p v-if="disabledReason" class="text-xs text-muted-foreground">{{ disabledReason }}</p>
        </div>

        <section v-if="result" aria-labelledby="source-import-result-title" class="grid gap-2">
          <h3 id="source-import-result-title" class="text-sm font-semibold text-foreground">提交结果</h3>

          <Alert v-if="receipt && provesSuccess" variant="default">
            <CheckCircle2 class="mt-0.5 size-5 shrink-0 text-success" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>本次导入成功</AlertTitle>
              <AlertDescription>
                来源与操作号都与本次提交一致，服务端回执 status=success。成功只代表证据写入；不会授权、收录、试测或同步下游。
              </AlertDescription>
            </div>
          </Alert>

          <Alert v-else-if="receipt" variant="destructive">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>HTTP 200，但这次没有成功写入</AlertTitle>
              <AlertDescription>
                回执状态为「{{ receiptCopy?.text }}」。200 只表示服务端收到并记录了这次操作；以 status 为准。
              </AlertDescription>
            </div>
          </Alert>

          <Alert v-else-if="isUnknown" variant="default">
            <CircleHelp class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>
                {{ isResponseInvalid ? '服务端返回的成功响应不可信，按结果未知处理' : '结果未知，先读取回执' }}
              </AlertTitle>
              <AlertDescription>
                <template v-if="isResponseInvalid">
                  响应的来源、操作号、来源类型、状态、时间、许可或快照不符合契约，不能当作成功，也不能刷新为成功。
                  先成功读取回执，再用同一来源、操作号与请求体显式重放。
                </template>
                <template v-else>
                  网络、超时或服务端错误可能发生在写入前后。GET 只能看到历史回执，且不包含请求指纹；即使操作号相同，
                  也不能证明本次请求体已写入。先读取回执，再用原来源、原操作号与同一请求体显式重放；不要换号，也不要自动重发。
                </template>
              </AlertDescription>
            </div>
          </Alert>

          <Alert v-else-if="result.kind === 'conflict'" variant="destructive">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>操作号冲突（409）</AlertTitle>
              <AlertDescription>
                同一来源与操作号已经记录了不同内容。原回执不会被覆盖；匹配的历史回执也不能结算这次冲突。
                先成功读取回执，再把 operation_id 改成新的值重新提交。草稿会保留。
              </AlertDescription>
            </div>
          </Alert>

          <Alert v-else-if="failureCopy" variant="destructive">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>{{ failureCopy.title }}</AlertTitle>
              <AlertDescription>
                {{ failureCopy.detail }}
                <span v-if="result.kind === 'rejected'">服务端没有产生回执；修正后可以重新提交。</span>
              </AlertDescription>
            </div>
          </Alert>

          <dl v-if="receipt" class="grid gap-2 rounded-md border p-3 text-xs sm:grid-cols-2">
            <div>
              <dt class="text-muted-foreground">回执状态</dt>
              <dd class="flex flex-wrap items-center gap-1">
                <StatusBadge :tone="receiptCopy?.tone">{{ receiptCopy?.text }}</StatusBadge>
                <StatusBadge v-if="isThisOperation(receipt)" tone="success">本次提交的回执</StatusBadge>
                <StatusBadge v-else tone="warning">与本次提交不一致</StatusBadge>
              </dd>
            </div>
            <div>
              <dt class="text-muted-foreground">操作号</dt>
              <dd class="font-mono break-all">{{ receipt.operation_id }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">观察时间</dt>
              <dd>{{ receiptTime(receipt) }}</dd>
            </div>
            <div>
              <dt class="text-muted-foreground">许可依据</dt>
              <dd class="break-all">{{ receipt.permission }} · {{ receipt.permission_reference || '未登记' }}</dd>
            </div>
          </dl>

          <div v-if="receipt && receipt.snapshots.length" class="rounded-md border p-3 text-xs">
            <p class="font-medium text-foreground">快照（{{ receipt.snapshots.length }}）</p>
            <ul class="mt-1 space-y-1">
              <li v-for="snap in receipt.snapshots" :key="snap.snapshot_id" class="break-all text-muted-foreground">
                站点 {{ snap.site_id }} · 快照 {{ snap.snapshot_id }}
                <StatusBadge v-if="snap.review_required" tone="warning">待核对</StatusBadge>
              </li>
            </ul>
          </div>

          <p v-if="submitted" class="text-xs text-muted-foreground">
            本次提交固定使用操作号 <code class="break-all">{{ submitted.operationId }}</code>；
            未知结果只允许在读取回执后用同一操作号与同一请求体重放。
          </p>

          <div class="flex flex-wrap gap-2">
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-action="read-import-receipts"
              :disabled="state.reading || busy"
              @click="onReadReceipts"
            >
              <LoaderCircle v-if="state.reading" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
              <RefreshCw v-else aria-hidden="true" />
              读取回执
            </Button>
            <Button
              v-if="result.kind === 'unknown'"
              type="button"
              size="sm"
              variant="outline"
              data-action="replay-import"
              :disabled="!canReplay"
              @click="onReplay"
            >
              用原操作号重放同一请求
            </Button>
          </div>
          <p v-if="result.kind === 'unknown' && !state.receiptsRead" class="text-xs text-muted-foreground">
            成功读取回执之后才解锁重放；重放只使用首次提交的来源、操作号和请求体，不读取当前草稿。
          </p>
          <p v-if="result.kind === 'unknown' && state.receiptsRead" class="text-xs text-muted-foreground">
            已读取历史回执；它们不结算本次请求。请用原操作号与同一请求体显式重放。
          </p>
          <p v-if="result.kind === 'conflict' && state.receiptsRead" class="text-xs text-muted-foreground">
            已读取历史回执；它们不结算本次冲突。请修改 JSON 里的 operation_id 后重新提交。
          </p>
          <p v-if="state.receiptsError" class="text-xs text-danger">
            回执读取失败：{{ errorDetail(state.receiptsError) }}
          </p>
        </section>

        <section aria-labelledby="source-import-receipts-title" class="grid gap-2">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <h3 id="source-import-receipts-title" class="text-sm font-semibold text-foreground">当前回执</h3>
            <Button
              type="button"
              size="sm"
              variant="outline"
              data-action="read-panel-receipts"
              :disabled="state.reading || busy"
              @click="onReadReceipts"
            >
              <RefreshCw aria-hidden="true" />
              刷新回执
            </Button>
          </div>
          <p class="text-xs text-muted-foreground">
            服务端按提交顺序返回 latest 与 last_success；两者都是 null 时表示尚无记录。
            历史回执不含请求指纹，即使操作号相同也不能证明当前请求体已写入。
          </p>
          <dl class="grid gap-2 rounded-md border p-3 text-xs sm:grid-cols-2">
            <div>
              <dt class="text-muted-foreground">最新回执</dt>
              <dd v-if="receipts?.latest" class="mt-0.5 flex flex-wrap items-center gap-1">
                <StatusBadge :tone="receiptStatusCopy(receipts.latest.status).tone">
                  {{ receiptStatusCopy(receipts.latest.status).text }}
                </StatusBadge>
                <code class="break-all">{{ receipts.latest.operation_id }}</code>
                <StatusBadge v-if="isThisOperation(receipts.latest)" tone="warning">
                  同操作号历史回执（无请求指纹）
                </StatusBadge>
                <span class="text-muted-foreground">{{ receiptTime(receipts.latest) }}</span>
              </dd>
              <dd v-else class="mt-0.5 text-muted-foreground">
                {{ state.receipts === null ? '尚未读取' : '尚无记录' }}
              </dd>
            </div>
            <div>
              <dt class="text-muted-foreground">上次成功</dt>
              <dd v-if="receipts?.last_success" class="mt-0.5 flex flex-wrap items-center gap-1">
                <StatusBadge tone="success">导入成功</StatusBadge>
                <code class="break-all">{{ receipts.last_success.operation_id }}</code>
                <StatusBadge v-if="isThisOperation(receipts.last_success)" tone="warning">
                  同操作号历史回执（无请求指纹）
                </StatusBadge>
                <span class="text-muted-foreground">{{ receiptTime(receipts.last_success) }}</span>
              </dd>
              <dd v-else class="mt-0.5 text-muted-foreground">
                {{ state.receipts === null ? '尚未读取' : '尚无成功记录' }}
              </dd>
            </div>
          </dl>
        </section>

        <footer class="flex flex-wrap items-center justify-between gap-2 border-t pt-3">
          <p class="max-w-md text-xs text-muted-foreground">
            不会访问 JSON 中的任何 URL；不要粘贴凭据、验证码或二次验证信息。
          </p>
          <DialogClose as-child>
            <Button type="button" variant="outline">关闭</Button>
          </DialogClose>
        </footer>
      </div>
    </DialogContent>
  </Dialog>
</template>
