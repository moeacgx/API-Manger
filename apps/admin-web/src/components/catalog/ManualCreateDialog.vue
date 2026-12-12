<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { LoaderCircle, Plus, RefreshCw, TriangleAlert, X } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import {
  useCatalogManualCreate,
  type ManualTarget,
  type UseCatalogManualCreateOptions,
} from '@/composables/useCatalogManualCreate'
import { describeCatalogError } from '@/lib/catalog-error'
import { stableKeyMessage, type ManualCreated } from '@/lib/catalog-manual-create'
import { displayNameMessage } from '@/lib/catalog-metadata'

// 管理员手动新增：在已选站点下新增分组，或在已选分组下新增模型线路。
// 只提交稳定键与显示名称；对象默认未上架，授权、报价、试测、分类与来源各自独立。

const props = defineProps<{
  open: boolean
  target: ManualTarget | null
  /** 组件测试注入；生产里使用同源客户端。 */
  api?: UseCatalogManualCreateOptions['api']
}>()
const emit = defineEmits<{ 'update:open': [open: boolean]; created: [created: ManualCreated] }>()

const {
  parent, phase, loadError, reloadError, reloading, draftKey, draftName, saving, saveError,
  submitted, created, block, notice, keyResult, nameResult, submitBlocker, canSubmit,
  open: loadTarget, reload, submit, reset,
} = useCatalogManualCreate({ api: props.api })

const isGroup = computed(() => props.target?.kind !== 'line')
const title = computed(() => (isGroup.value ? '新增分组' : '新增模型线路'))
const parentLabel = computed(() => (isGroup.value ? '所属站点' : '所属分组'))
const keyLabel = computed(() => (isGroup.value ? '上游分组键（稳定键）' : '模型调用键（稳定键）'))
const nameLabel = computed(() => (isGroup.value ? '分组显示名称' : '模型显示名称'))
const loadCopy = computed(() => describeCatalogError(loadError.value))
const reloadCopy = computed(() => describeCatalogError(reloadError.value))
const saveCopy = computed(() => describeCatalogError(saveError.value))
const keyError = computed(() => {
  const r = keyResult.value
  return r.ok || r.reason === 'empty' ? null : stableKeyMessage(r.reason)
})
const nameError = computed(() => {
  const r = nameResult.value
  return r.ok || r.reason === 'empty' ? null : displayNameMessage(r.reason)
})
const blockCopy = computed(() => {
  switch (block.value) {
    case 'conflict':
      return { title: '版本或重复冲突', detail: '草稿没有提交，也不会自动重发。请先读取当前父级版本，并核对目录里是否已有同键对象，再决定是否重新提交。' }
    case 'unknown':
      return { title: '提交结果未知', detail: `${saveCopy.value.detail} 重新读取只能确认父级当前版本，不能证明上一次提交是否成功；请先到目录核对，再由你决定是否提交。` }
    case 'denied':
      return { title: '没有新增权限', detail: '会话仍然有效，但服务端没有授予新增权限。这里不会自动重发；先重新读取，仍被拒绝时请联系管理员。' }
    case 'missing':
      return { title: '所选父级已不存在', detail: '请重新读取确认；仍不存在时关闭后重新选择。' }
    default:
      return null
  }
})

const reloadButton = ref<{ $el?: HTMLElement } | null>(null)
watch(block, async (value) => {
  if (!value) return
  await nextTick()
  reloadButton.value?.$el?.focus()
})

watch(
  () => props.open,
  (open) => {
    if (open && props.target) void loadTarget(props.target)
    else if (!open) reset()
  },
  { immediate: true },
)
watch(
  () => props.target,
  (next, previous) => {
    if (!props.open || !next) return
    if (previous && previous.kind === next.kind && previous.parentId === next.parentId) return
    void loadTarget(next)
  },
)

function onUpdateOpen(value: boolean) {
  // 提交进行中不允许关闭：否则会中止请求，把“结果未知”弄丢。
  if (!value && saving.value) return
  if (!value) reset()
  emit('update:open', value)
}

async function onSubmit() {
  if (!canSubmit.value) return
  const result = await submit()
  if (result.ok) emit('created', result.value)
}

function retryLoad() {
  if (props.target) void loadTarget(props.target)
}
</script>

<template>
  <Dialog :open="open" @update:open="onUpdateOpen">
    <DialogContent class="w-[min(94vw,34rem)]">
      <form class="space-y-4 p-4 sm:p-5" @submit.prevent="onSubmit">
        <div class="flex items-start justify-between gap-3">
          <div class="min-w-0">
            <DialogTitle class="break-words">{{ title }}</DialogTitle>
            <DialogDescription class="mt-1 text-sm break-words">
              {{ parentLabel }}：{{ target?.parentName }}。新对象默认为「人工录入 · 未上架」；授权、报价、试测、分类与来源各自处理，这里不会触发它们。
            </DialogDescription>
          </div>
          <DialogClose as-child>
            <Button type="button" variant="ghost" size="sm" :disabled="saving">
              <X aria-hidden="true" />
              <span class="sr-only">关闭新增</span>
            </Button>
          </DialogClose>
        </div>

        <div v-if="phase === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground">
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取父级当前版本…
        </div>

        <Alert v-else-if="phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ loadCopy.title }}</AlertTitle>
            <AlertDescription>{{ loadCopy.detail }}</AlertDescription>
            <div><Button type="button" variant="outline" size="sm" class="mt-2" @click="retryLoad">重新读取</Button></div>
          </div>
        </Alert>

        <template v-else-if="parent">
          <p class="text-xs text-muted-foreground">基于父级资料 v{{ parent.version }}；提交时作为 expected_parent_version。</p>
          <div class="space-y-1.5">
            <Label for="manual-key">{{ keyLabel }}</Label>
            <Input id="manual-key" v-model="draftKey" autocomplete="off" :disabled="saving || !!created" :aria-invalid="keyError ? 'true' : undefined" aria-describedby="manual-key-hint" />
            <p id="manual-key-hint" class="text-xs break-words text-muted-foreground">原样保存：保留大小写、命名空间与内部空格；非空，最多 200 字节，首尾不能有空白。</p>
            <p v-if="keyError" class="text-sm text-danger">{{ keyError }}</p>
          </div>
          <div class="space-y-1.5">
            <Label for="manual-name">{{ nameLabel }}</Label>
            <Input id="manual-name" v-model="draftName" autocomplete="off" :disabled="saving || !!created" :aria-invalid="nameError ? 'true' : undefined" />
            <p v-if="nameError" class="text-sm text-danger">{{ nameError }}</p>
          </div>

          <section v-if="submitted && !created" class="rounded-md border border-dashed bg-card p-3 text-sm" aria-label="本次提交快照">
            <p class="text-xs font-medium text-muted-foreground">本次提交快照（基于父级 v{{ submitted.expected_parent_version }}，只读）</p>
            <p class="mt-1 font-mono text-xs break-all">{{ submitted.stable_key }}</p>
            <p class="break-words">{{ submitted.display_name }}</p>
          </section>

          <Alert v-if="blockCopy" :variant="block === 'unknown' ? 'warning' : 'destructive'" data-testid="manual-block">
            <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>{{ blockCopy.title }}</AlertTitle>
              <AlertDescription>{{ blockCopy.detail }}</AlertDescription>
              <div>
                <Button ref="reloadButton" type="button" variant="outline" size="sm" class="mt-2" :disabled="reloading || saving" @click="reload">
                  <LoaderCircle v-if="reloading" class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
                  <RefreshCw v-else aria-hidden="true" />
                  {{ reloading ? '正在读取' : '重新读取父级版本并保留草稿' }}
                </Button>
              </div>
            </div>
          </Alert>
          <Alert v-else-if="saveError" variant="destructive" data-testid="manual-error">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>{{ saveCopy.title }}</AlertTitle>
              <AlertDescription>{{ saveCopy.detail }}</AlertDescription>
            </div>
          </Alert>
          <Alert v-if="reloadError" variant="destructive" data-testid="manual-reload-error">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <AlertDescription>重新读取失败：{{ reloadCopy.title }}。草稿与阻止状态都保留，请再次读取。</AlertDescription>
          </Alert>
          <Alert v-if="notice" variant="default" data-testid="manual-notice">
            <p class="text-sm break-words text-foreground" role="status" aria-atomic="true">{{ notice }}</p>
          </Alert>
          <p v-if="submitBlocker" id="manual-blocker" class="text-xs break-words text-foreground" data-testid="manual-blocker">{{ submitBlocker }}</p>

          <div class="flex flex-wrap justify-end gap-2">
            <DialogClose as-child>
              <Button type="button" variant="ghost" :disabled="saving">{{ created ? '完成' : '取消' }}</Button>
            </DialogClose>
            <Button type="submit" :disabled="!canSubmit" :aria-describedby="submitBlocker ? 'manual-blocker' : undefined">
              <LoaderCircle v-if="saving" class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
              <Plus v-else aria-hidden="true" />
              {{ saving ? '提交中' : title }}
            </Button>
          </div>
        </template>
      </form>
    </DialogContent>
  </Dialog>
</template>
