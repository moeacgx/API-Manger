<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { ImageUp, LoaderCircle, RefreshCw, Save, TriangleAlert, X } from '@lucide/vue'
import type { CatalogMetadata } from '@/api/catalog'
import type { SiteConnectionApi } from '@/api/site-api-connection'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import SiteApiConnectionPanel from './SiteApiConnectionPanel.vue'
import {
  useCatalogMetadata,
  type IconDraftMode,
  type MetadataTarget,
  type UseCatalogMetadataOptions,
} from '@/composables/useCatalogMetadata'
import { describeCatalogError } from '@/lib/catalog-error'
import {
  DISPLAY_NAME_MAX_CHARS,
  ICON_MAX_BYTES,
  formatByteSize,
  iconModeText,
  trimDisplayName,
} from '@/lib/catalog-metadata'

// 展示资料编辑：站点、分组与模型线路共用同一个表单。
// 只改 display_name（站点另可改图标）；入口、授权、收录、模型键、价格、标签与上架
// 都留在各自流程里。冲突只保留草稿并要求显式重读，结果未知时绝不宣称保存成功。

const props = defineProps<{
  open: boolean
  target: MetadataTarget | null
  /** 组件测试注入；生产里使用同源客户端。 */
  api?: UseCatalogMetadataOptions['api']
  /** 「API 连接」页签的注入点；生产里使用同源客户端。 */
  connectionApi?: SiteConnectionApi
  accountId?: string | null
  /** 站点操作弹窗已有标题、关闭和焦点范围，只嵌入资料表单。 */
  embedded?: boolean
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  saved: [metadata: CatalogMetadata]
}>()

const {
  record,
  phase,
  loadError,
  reloadError,
  reloading,
  draftName,
  draftIconMode,
  draftIconFile,
  fileError,
  fileReading,
  saving,
  saveError,
  submitted,
  notice,
  conflict,
  resultUnknown,
  denied,
  nameResult,
  saveBlocker,
  canSave,
  open: loadTarget,
  reload,
  save,
  selectIconMode,
  chooseIconFile,
  reset,
} = useCatalogMetadata({ api: props.api })

const kind = computed(() => props.target?.kind ?? 'site')
const dirty = computed(() => !!record.value && (
  draftName.value !== record.value.display_name || draftIconMode.value !== 'keep' || fileReading.value
))
defineExpose({ saving, dirty })

// 站点编辑打开时默认停在「API 连接」，与已确认的预览一致；
// 分组与模型线路没有页签，始终显示唯一的资料表单。
function defaultTabFor(targetKind: CatalogMetadata['kind']): 'profile' | 'api' {
  return targetKind === 'site' && props.accountId ? 'api' : 'profile'
}

const activeTab = ref<'profile' | 'api'>(defaultTabFor(kind.value))

const title = computed(() => {
  switch (kind.value) {
    case 'site':
      return '编辑站点资料'
    case 'group':
      return '编辑分组资料'
    case 'line':
      return '编辑模型线路资料'
  }
})

const description = computed(() => {
  switch (kind.value) {
    case 'site':
      return props.accountId
        ? '站点资料只修改公共展示名称和图标；API 连接严格限于当前账号。'
        : '站点资料只修改公共展示名称和图标。请从站点账号管理中选择账号后编辑其连接；不会使用站点级连接替代账号连接。'
    case 'group':
      return '只修改分组展示名称。所属站点、确认标签与上架状态各自管理。'
    case 'line':
      return '只修改模型线路的展示名称。调用键、所属分组、价格与上架状态各自管理。'
  }
})

const nameLabel = computed(() => {
  switch (kind.value) {
    case 'site':
      return '站点名称'
    case 'group':
      return '分组显示名称'
    case 'line':
      return '模型显示名称'
  }
})

const loadCopy = computed(() => describeCatalogError(loadError.value))
const reloadCopy = computed(() => describeCatalogError(reloadError.value))
const saveCopy = computed(() => describeCatalogError(saveError.value))

const nameError = computed(() =>
  nameResult.value.ok ? null : nameResult.value.reason === 'empty' ? null : saveBlockerText(),
)
// 纯控制字符不是“空输入”：要标成非法并给出提示，不能像空名称那样静默。
const nameInvalid = computed(
  () =>
    !nameResult.value.ok &&
    (nameResult.value.reason === 'control' || trimDisplayName(draftName.value) !== ''),
)

function saveBlockerText(): string | null {
  // 名称本身的问题优先于“没有改动”之类的其它状态，让管理员先看到要改什么。
  const blocker = saveBlocker.value
  if (!blocker) return null
  if (blocker.startsWith('显示名称')) return blocker
  return null
}

// 计数口径与提交时的裁剪保持一致。
const characterCount = computed(() => Array.from(trimDisplayName(draftName.value)).length)
const needsReload = computed(() => conflict.value || resultUnknown.value || denied.value)

const reloadButton = ref<{ $el?: HTMLElement } | null>(null)
const nameInput = ref<{ $el?: HTMLElement } | null>(null)

watch(needsReload, async (value) => {
  if (!value) return
  await nextTick()
  reloadButton.value?.$el?.focus()
})

watch(
  () => props.open,
  (open) => {
    if (open && props.target) {
      activeTab.value = defaultTabFor(props.target.kind)
      void loadTarget(props.target)
      return
    }
    if (!open) {
      reset()
      // 关闭即回到该对象下次打开时的默认页签，不留下上一次的选中状态。
      activeTab.value = defaultTabFor(props.target?.kind ?? 'site')
    }
  },
  { immediate: true },
)

watch(
  () => props.target,
  (next, previous) => {
    if (!props.open || !next) return
    if (previous && previous.kind === next.kind && previous.id === next.id) return
    activeTab.value = defaultTabFor(next.kind)
    void loadTarget(next)
  },
)

function onUpdateOpen(value: boolean) {
  // 保存进行中拒绝一切关闭入口：reset() 会 abort 请求、清空草稿与提交快照，
  // 而浏览器取消并不能证明服务端事务没有提交，迟到的回执也就无法再刷新界面。
  if (!value && saving.value) return
  if (!value) {
    reset()
    activeTab.value = defaultTabFor(props.target?.kind ?? 'site')
  }
  emit('update:open', value)
}

// Esc 与遮罩点击同样在保存未决时被拦下；只在当前编辑器内处理，不改共用 Dialog。
function onEscapeKeyDown(event: KeyboardEvent) {
  if (saving.value) event.preventDefault()
}

function onOutsideInteraction(event: Event) {
  if (saving.value) event.preventDefault()
}

async function onSave() {
  if (!canSave.value) return
  const result = await save()
  if (result.ok) emit('saved', result.value)
  else if (nameInvalid.value) {
    await nextTick()
    nameInput.value?.$el?.focus()
  }
}

function onFileChange(event: Event) {
  const input = event.target as HTMLInputElement | null
  const file = input?.files?.[0] ?? null
  void chooseIconFile(file)
}

function retryLoad() {
  if (props.target) void loadTarget(props.target)
}

const radioClass =
  'inline-flex min-h-9 cursor-pointer items-center gap-2 rounded-md border border-border bg-card px-3 py-1 text-sm has-[:checked]:border-primary has-[:checked]:bg-accent has-[:checked]:text-accent-foreground has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-ring'

function onIconMode(mode: IconDraftMode) {
  selectIconMode(mode)
}
</script>

<template>
  <component :is="embedded ? 'div' : Dialog" :open="embedded ? undefined : open" @update:open="onUpdateOpen">
    <component
      :is="embedded ? 'div' : DialogContent"
      :class="embedded ? 'min-w-0' : 'w-[min(94vw,34rem)]'"
      @escape-key-down="onEscapeKeyDown"
      @pointer-down-outside="onOutsideInteraction"
      @interact-outside="onOutsideInteraction"
    >
      <div class="space-y-4" :class="embedded ? '' : 'p-4 sm:p-5'">
        <div v-if="!embedded" class="flex items-start justify-between gap-3">
          <div class="min-w-0">
            <DialogTitle class="break-words">{{ title }}</DialogTitle>
            <DialogDescription class="mt-1 text-sm break-words">
              {{ description }}
            </DialogDescription>
          </div>
          <DialogClose as-child>
            <Button type="button" variant="ghost" size="sm" :disabled="saving">
              <X aria-hidden="true" />
              <span class="sr-only">关闭资料编辑</span>
            </Button>
          </DialogClose>
        </div>

        <div
          v-if="phase === 'loading'"
          role="status"
          class="flex items-center gap-2 text-sm text-muted-foreground"
        >
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取当前资料…
        </div>

        <Alert v-else-if="phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ loadCopy.title }}</AlertTitle>
            <AlertDescription>{{ loadCopy.detail }}</AlertDescription>
            <div>
              <Button type="button" variant="outline" size="sm" class="mt-2" @click="retryLoad">
                重新读取
              </Button>
            </div>
          </div>
        </Alert>

        <template v-else-if="record">
          <Tabs v-model="activeTab" class="space-y-4">
            <TabsList v-if="kind === 'site' && !embedded" aria-label="站点编辑类别">
              <TabsTrigger value="profile">站点资料</TabsTrigger>
              <TabsTrigger v-if="accountId" value="api">API 连接</TabsTrigger>
            </TabsList>
            <TabsContent
              value="profile"
              force-mount
              class="space-y-4 data-[state=inactive]:hidden"
            >
          <form class="space-y-4" @submit.prevent="onSave">
          <div class="space-y-1.5">
            <Label for="metadata-name">{{ nameLabel }}</Label>
            <Input
              id="metadata-name"
              ref="nameInput"
              v-model="draftName"
              autocomplete="off"
              :disabled="saving"
              :aria-invalid="nameInvalid ? 'true' : undefined"
              aria-describedby="metadata-name-hint"
            />
            <p id="metadata-name-hint" class="text-xs break-words text-muted-foreground">
              去首尾空白后 1–{{ DISPLAY_NAME_MAX_CHARS }} 个字符（最多 320 字节），不能包含换行或控制字符。
              只改展示名称，不改入口、授权、收录、模型键、价格、标签或上架状态。
            </p>
            <p v-if="nameError" class="text-sm text-danger">{{ nameError }}</p>
            <p class="text-xs text-muted-foreground">
              {{ characterCount }}/{{ DISPLAY_NAME_MAX_CHARS }} 字符
            </p>
          </div>

          <fieldset v-if="kind === 'site'" class="space-y-2">
            <legend class="text-sm font-medium text-foreground">站点图标</legend>
            <p class="text-xs break-words text-muted-foreground">
              站点、分组列表、详情和收藏共用同一个图标。保留当前，恢复自动（来源图标或站名首字），
              或指定本机 PNG / JPEG（最多 {{ formatByteSize(ICON_MAX_BYTES) }}）。
            </p>
            <div class="flex flex-wrap gap-2" role="radiogroup" aria-label="站点图标来源">
              <label :class="radioClass">
                <input
                  type="radio"
                  name="metadata-icon"
                  class="sr-only"
                  value="keep"
                  :checked="draftIconMode === 'keep'"
                  :disabled="saving"
                  @change="onIconMode('keep')"
                />
                <span>保留当前</span>
              </label>
              <label :class="radioClass">
                <input
                  type="radio"
                  name="metadata-icon"
                  class="sr-only"
                  value="automatic"
                  :checked="draftIconMode === 'automatic'"
                  :disabled="saving"
                  @change="onIconMode('automatic')"
                />
                <span>恢复自动</span>
              </label>
              <label :class="radioClass">
                <input
                  type="radio"
                  name="metadata-icon"
                  class="sr-only"
                  value="custom"
                  :checked="draftIconMode === 'custom'"
                  :disabled="saving"
                  @change="onIconMode('custom')"
                />
                <span>指定本机图片</span>
              </label>
            </div>

            <div
              v-if="draftIconMode === 'custom'"
              class="space-y-2 rounded-md border bg-background p-2"
            >
              <Label for="metadata-icon-file">本机图片</Label>
              <input
                id="metadata-icon-file"
                type="file"
                accept="image/png,image/jpeg"
                :disabled="saving"
                class="block w-full text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60"
                @change="onFileChange"
              />
              <div v-if="draftIconFile" class="flex flex-wrap items-center gap-3">
                <img
                  :src="draftIconFile.previewUrl"
                  alt=""
                  class="size-10 rounded-md border object-contain"
                />
                <p class="text-xs break-all text-muted-foreground">
                  {{ draftIconFile.fileName }} · {{ formatByteSize(draftIconFile.byteLength) }}
                </p>
              </div>
              <p class="text-xs text-muted-foreground">
                <ImageUp class="mr-1 inline size-4 align-text-bottom" aria-hidden="true" />
                只读取这一张本机文件；不接收网址，也不上传任何凭据。
              </p>
              <p v-if="fileReading" class="text-xs text-muted-foreground" role="status">
                正在读取本机图片…
              </p>
              <p v-if="fileError" class="text-sm text-danger">{{ fileError }}</p>
            </div>
          </fieldset>

          <section
            class="rounded-md border bg-background p-3 text-sm"
            aria-label="当前已保存的资料"
          >
            <p class="font-medium text-foreground">当前已保存（v{{ record.version }}）</p>
            <p class="mt-1 break-words text-foreground">{{ record.display_name }}</p>
            <p v-if="kind === 'site'" class="mt-0.5 text-xs text-muted-foreground">
              图标：{{ iconModeText(record.icon_mode) }}
            </p>
          </section>

          <section
            v-if="submitted"
            class="rounded-md border border-dashed bg-card p-3 text-sm"
            aria-label="本次提交快照"
          >
            <p class="text-xs font-medium text-muted-foreground">
              本次提交快照（基于 v{{ submitted.version }}，只读）
            </p>
            <p class="mt-1 break-words text-foreground">{{ submitted.display_name }}</p>
            <p v-if="submitted.icon_mode" class="mt-0.5 text-xs text-muted-foreground">
              图标：{{ iconModeText(submitted.icon_mode) }}
            </p>
          </section>

          <Alert v-if="conflict" variant="destructive" data-testid="metadata-conflict">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>版本冲突：这份资料已被更新</AlertTitle>
              <AlertDescription>
                草稿没有保存，也不会自动重试或覆盖。请先读取当前版本，再自己决定是否重新提交。
              </AlertDescription>
              <div>
                <Button
                  ref="reloadButton"
                  type="button"
                  variant="outline"
                  size="sm"
                  class="mt-2"
                  :disabled="reloading || saving"
                  @click="reload"
                >
                  <LoaderCircle
                    v-if="reloading"
                    class="size-4 animate-spin motion-reduce:animate-none"
                    aria-hidden="true"
                  />
                  <RefreshCw v-else aria-hidden="true" />
                  {{ reloading ? '正在读取' : '读取新版并保留草稿' }}
                </Button>
              </div>
            </div>
          </Alert>

          <Alert v-else-if="resultUnknown" variant="warning" data-testid="metadata-unknown">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>提交结果未知</AlertTitle>
              <AlertDescription>
                {{ saveCopy.detail }}
                重新读取只能确认服务端当前的值，不能证明上一次保存成功；读取之后再由你决定是否提交。
              </AlertDescription>
              <div>
                <Button
                  ref="reloadButton"
                  type="button"
                  variant="outline"
                  size="sm"
                  class="mt-2"
                  :disabled="reloading || saving"
                  @click="reload"
                >
                  <LoaderCircle
                    v-if="reloading"
                    class="size-4 animate-spin motion-reduce:animate-none"
                    aria-hidden="true"
                  />
                  <RefreshCw v-else aria-hidden="true" />
                  {{ reloading ? '正在读取' : '重新读取当前资料' }}
                </Button>
              </div>
            </div>
          </Alert>

          <Alert v-else-if="denied" variant="destructive" data-testid="metadata-denied">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>没有保存这份资料的权限</AlertTitle>
              <AlertDescription>
                会话仍然有效，但服务端没有授予写入权限。这里不会自动重发；先重新读取确认当前值，
                仍被拒绝时请联系管理员调整授权。
              </AlertDescription>
              <div>
                <Button
                  ref="reloadButton"
                  type="button"
                  variant="outline"
                  size="sm"
                  class="mt-2"
                  :disabled="reloading || saving"
                  @click="reload"
                >
                  <LoaderCircle
                    v-if="reloading"
                    class="size-4 animate-spin motion-reduce:animate-none"
                    aria-hidden="true"
                  />
                  <RefreshCw v-else aria-hidden="true" />
                  {{ reloading ? '正在读取' : '重新读取当前资料' }}
                </Button>
              </div>
            </div>
          </Alert>

          <Alert v-else-if="saveError" variant="destructive" data-testid="metadata-save-error">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>{{ saveCopy.title }}</AlertTitle>
              <AlertDescription>{{ saveCopy.detail }}</AlertDescription>
            </div>
          </Alert>

          <Alert v-if="reloadError" variant="destructive" data-testid="metadata-reload-error">
            <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
            <div class="grid gap-1">
              <AlertTitle>重新读取失败：{{ reloadCopy.title }}</AlertTitle>
              <AlertDescription>
                {{ reloadCopy.detail }}
                草稿与冲突状态都保留；请再次读取后再决定。
              </AlertDescription>
            </div>
          </Alert>

          <Alert v-if="notice" variant="default" data-testid="metadata-notice">
            <p class="text-sm break-words text-foreground" role="status" aria-atomic="true">
              {{ notice }}
            </p>
          </Alert>

          <p
            v-if="saveBlocker"
            id="metadata-save-blocker"
            class="text-xs break-words text-foreground"
            data-testid="metadata-save-blocker"
          >
            {{ saveBlocker }}
          </p>

          <div class="flex flex-wrap justify-end gap-2">
            <DialogClose v-if="!embedded" as-child>
              <Button type="button" variant="ghost" :disabled="saving">取消</Button>
            </DialogClose>
            <Button
              type="submit"
              :disabled="!canSave"
              :aria-describedby="saveBlocker ? 'metadata-save-blocker' : undefined"
            >
              <LoaderCircle
                v-if="saving"
                class="size-4 animate-spin motion-reduce:animate-none"
                aria-hidden="true"
              />
              <Save v-else aria-hidden="true" />
              {{ saving ? '保存中' : '保存资料' }}
            </Button>
          </div>
          </form>
            </TabsContent>
            <TabsContent v-if="kind === 'site' && accountId" value="api" class="space-y-4">
              <SiteApiConnectionPanel :key="JSON.stringify([record.id, accountId])" :site-id="record.id" :account-id="accountId" :api="connectionApi" />
            </TabsContent>
          </Tabs>
        </template>
      </div>
    </component>
  </component>
</template>
