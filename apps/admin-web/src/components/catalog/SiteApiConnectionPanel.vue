<script setup lang="ts">
import { computed, watch } from 'vue'
import { CheckCircle2, LoaderCircle, RefreshCw, Save, TriangleAlert } from '@lucide/vue'
import {
  isConnectionMethod,
  type ConnectionMethod,
  type SiteConnection,
  type SiteConnectionApi,
} from '@/api/site-api-connection'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useSiteApiConnection } from '@/composables/useSiteApiConnection'
import {
  accountFieldLabel,
  credentialLabel,
  describeConnectionError,
  methodLabel,
  methodNote,
  platformLabel,
} from '@/lib/site-api-connection'

// 「API 连接」页签：管理员手动填写地址、方式与凭据，显式测试，测试通过才能保存。
// 只读取页签打开时的同源连接；没有演示预填，也不把地址渲染成可点击外链。

const props = defineProps<{
  siteId: string
  accountId?: string | null
  /** 组件测试注入；生产里使用同源客户端。 */
  api?: SiteConnectionApi
}>()

const state = useSiteApiConnection({ api: props.api, accountId: props.accountId })
const emit = defineEmits<{ saved: [record: SiteConnection] }>()
const dirty = computed(() => {
  const record = state.record.value
  if (!record) return false
  const method = record.connection ? (state.methodUnavailable.value ? null : record.connection.method) : record.methods[0]?.kind ?? null
  return !!state.draftSecret.value || !!state.draftAccount.value ||
    state.draftAddress.value !== (record.connection?.api_base_url ?? '') || state.draftMethod.value !== method
})
defineExpose({ saving: state.saving, dirty })

async function saveConnection() {
  const result = await state.save()
  if (result.ok && result.value) emit('saved', result.value)
}

watch(
  () => props.siteId,
  (id) => {
    void state.open(id)
  },
  { immediate: true },
)

const loadCopy = computed(() =>
  state.loadError.value ? describeConnectionError(state.loadError.value) : null,
)

const notice = computed(() => state.notice.value)
const credentialName = computed(() => credentialLabel(state.draftMethod.value))
const note = computed(() => methodNote(state.draftMethod.value))
const hasConnection = computed(() => Boolean(state.record.value?.connection))
const unavailable = computed(
  () => state.record.value?.availability === 'unconfigured',
)

const selectClass =
  'flex min-h-11 w-full rounded-md border border-input bg-card px-3 py-2 text-sm text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:cursor-not-allowed disabled:opacity-60'

function onMethodChange(event: Event) {
  const value = (event.target as HTMLSelectElement | null)?.value ?? ''
  if (isConnectionMethod(value)) state.setMethod(value as ConnectionMethod)
}
</script>

<template>
  <section class="space-y-4" aria-label="API 连接">
    <div
      v-if="state.phase.value === 'loading'"
      role="status"
      data-testid="site-connection-loading"
      class="flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取当前连接…
    </div>

    <Alert v-else-if="state.phase.value === 'error'" variant="destructive" data-testid="site-connection-error">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ loadCopy?.title ?? '读取失败' }}</AlertTitle>
        <AlertDescription>{{ loadCopy?.detail }}</AlertDescription>
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            class="mt-2"
            :disabled="state.reloading.value"
            @click="state.reload()"
          >
            <LoaderCircle
              v-if="state.reloading.value"
              class="size-4 animate-spin motion-reduce:animate-none"
              aria-hidden="true"
            />
            <RefreshCw v-else aria-hidden="true" />
            {{ state.reloading.value ? '正在读取' : '重新读取' }}
          </Button>
        </div>
      </div>
    </Alert>

    <template v-else-if="state.record.value">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <h2 class="text-sm font-semibold text-foreground">上游连接</h2>
        <Badge v-if="state.record.value.platform">
          {{ platformLabel(state.record.value.platform) }}
        </Badge>
      </div>

      <Alert v-if="unavailable" variant="warning" data-testid="site-connection-unavailable">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ props.accountId ? '此账号尚未开放 API 连接配置' : '旧站点连接需先选择账号核对' }}</AlertTitle>
          <AlertDescription>
            {{ props.accountId ? '部署尚未启用连接密钥，或此账号的许可缺失、过期。请检查所选账号许可；不会改用其他账号或站点级连接。' : '请从站点账号管理中选择一个确定的账号作用域；本站点级旧密封值不会回退用于账号请求。' }}
          </AlertDescription>
        </div>
      </Alert>

      <section
        class="rounded-md border bg-background p-3 text-sm"
        aria-label="当前连接"
        data-testid="site-connection-status"
      >
        <p class="flex items-center gap-2 font-medium text-foreground">
          <CheckCircle2 v-if="hasConnection" class="size-4 shrink-0 text-success" aria-hidden="true" />
          {{ hasConnection ? '已保存连接' : '尚未保存连接' }}
        </p>
        <p v-if="hasConnection" class="mt-1 break-all text-muted-foreground">
          {{ state.record.value.connection?.api_base_url }} ·
          {{ methodLabel(state.record.value.connection?.method ?? null) }}
        </p>
        <p v-else class="mt-1 text-xs text-muted-foreground">
          填写下方向上连接后先测试，测试通过才能保存。
        </p>
        <p v-if="state.methodUnavailable.value" class="mt-2 text-xs text-warning">
          当前保存的接入方式已不在这个站点的支持范围内，请重新选择并测试。
        </p>
        <p v-if="hasConnection" class="mt-2 text-xs text-muted-foreground">
          这里显示已保存的站点配置；现有作业不会因此自动改用新连接。
        </p>
      </section>

      <div class="space-y-1.5">
        <Label for="site-connection-address">API 地址</Label>
        <Input
          id="site-connection-address"
          :model-value="state.draftAddress.value"
          type="url"
          inputmode="url"
          autocomplete="off"
          spellcheck="false"
          placeholder="https://api.example.com"
          :disabled="state.controlsDisabled.value"
          :aria-invalid="state.addressProblem.value ? 'true' : undefined"
          aria-describedby="site-connection-address-hint"
          @update:model-value="state.setAddress"
        />
        <p id="site-connection-address-hint" class="text-xs break-words text-muted-foreground">
          必须是完整的 HTTPS 地址，不能包含用户名、密码、查询参数或片段。
        </p>
        <p v-if="state.addressProblem.value" class="text-sm text-danger">
          {{ state.addressProblem.value }}
        </p>
      </div>

      <div class="space-y-1.5">
        <Label for="site-connection-method">接入方式</Label>
        <select
          id="site-connection-method"
          :class="selectClass"
          :value="state.draftMethod.value ?? ''"
          :disabled="state.controlsDisabled.value"
          @change="onMethodChange"
        >
          <option value="" disabled>请选择该站点支持的接入方式</option>
          <option v-for="method in state.methods.value" :key="method.kind" :value="method.kind">
            {{ methodLabel(method.kind) }}
          </option>
        </select>
        <p v-if="state.methods.value.length === 0" class="text-xs text-warning">
          服务端没有登记这个站点可用的接入方式，无法测试或保存。
        </p>
      </div>

      <div v-if="state.accountField.value" class="space-y-1.5">
        <Label for="site-connection-account">{{ accountFieldLabel(state.accountField.value) }}</Label>
        <Input
          id="site-connection-account"
          :model-value="state.draftAccount.value"
          autocomplete="off"
          spellcheck="false"
          :disabled="state.controlsDisabled.value"
          @update:model-value="state.setAccount"
        />
      </div>

      <div class="space-y-1.5">
        <Label for="site-connection-secret">{{ credentialName }}</Label>
        <Input
          id="site-connection-secret"
          :model-value="state.draftSecret.value"
          type="password"
          autocomplete="new-password"
          :disabled="state.controlsDisabled.value"
          aria-describedby="site-connection-secret-hint"
          @update:model-value="state.setSecret"
        />
        <p id="site-connection-secret-hint" class="text-xs break-words text-muted-foreground">
          凭据只保存在这次弹窗的内存里，不会写进浏览器存储，也不会出现在错误提示中。
        </p>
        <p v-if="note" class="text-xs break-words text-muted-foreground">{{ note }}</p>
      </div>

      <Alert
        v-if="notice"
        :variant="notice.variant"
        data-testid="site-connection-notice"
      >
        <CheckCircle2
          v-if="notice.variant === 'default'"
          class="mt-0.5 size-5 shrink-0 text-success"
          aria-hidden="true"
        />
        <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ notice.title }}</AlertTitle>
          <AlertDescription>{{ notice.detail }}</AlertDescription>
        </div>
      </Alert>

      <p
        v-if="state.saveBlocker.value"
        class="text-xs break-words text-foreground"
        data-testid="site-connection-blocker"
      >
        {{ state.saveBlocker.value }}
      </p>

      <div class="flex flex-wrap justify-end gap-2">
        <Button
          v-if="state.conflict.value || state.denied.value || state.unknownResult.value"
          type="button"
          variant="outline"
          :disabled="state.busy.value"
          @click="state.reload()"
        >
          <LoaderCircle
            v-if="state.reloading.value"
            class="size-4 animate-spin motion-reduce:animate-none"
            aria-hidden="true"
          />
          <RefreshCw v-else aria-hidden="true" />
          {{ state.reloading.value ? '正在读取' : '重新读取' }}
        </Button>
        <Button
          type="button"
          variant="outline"
          :disabled="!state.canTest.value"
          :title="state.canTest.value ? undefined : state.testBlocker.value ?? undefined"
          @click="state.test()"
        >
          <LoaderCircle
            v-if="state.testing.value"
            class="size-4 animate-spin motion-reduce:animate-none"
            aria-hidden="true"
          />
          {{ state.testing.value ? '测试中' : '测试连接' }}
        </Button>
        <Button
          type="button"
          :disabled="!state.canSave.value"
          :title="state.canSave.value ? undefined : state.saveBlocker.value ?? undefined"
          @click="saveConnection"
        >
          <LoaderCircle
            v-if="state.saving.value"
            class="size-4 animate-spin motion-reduce:animate-none"
            aria-hidden="true"
          />
          <Save v-else aria-hidden="true" />
          {{ state.saving.value ? '保存中' : '保存连接' }}
        </Button>
      </div>
    </template>
  </section>
</template>
