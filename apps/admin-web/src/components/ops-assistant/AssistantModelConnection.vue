<script setup lang="ts">
import { computed, watch, onDeactivated, onActivated } from 'vue'
import { Box, CircleCheck, LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/vue'
import type { ModelConnectionApi } from '@/api/agent-model-connection'
import type { ModelConnectionErrorKind } from '@/api/agent-model-connection-contract'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Alert } from '@/components/ui/alert'
import { useAgentModelConnection } from '@/composables/useAgentModelConnection'

// 模型连接：API 地址、掩码令牌、获取模型、默认模型与单一保存动作。
// 只在设置抽屉打开（本组件挂载）时读取；获取/保存只在点击时发出。编辑只给管理员且服务端 can_manage 为真。
// 令牌只留在本组件的内存里，关闭即卸载并清除；反馈只用固定文案，不回显任何服务端原文。

const props = withDefaults(defineProps<{ role?: string; api?: ModelConnectionApi }>(), { role: 'reader' })
const emit = defineEmits<{ 'default-model': [model: string | null]; 'dismiss-unavailable': [] }>()

const c = useAgentModelConnection({ api: props.api })
let inactive = false
onDeactivated(() => { inactive = true; c.deactivate() })
onActivated(() => { if (inactive) void c.refresh(); inactive = false })
const { state, draft, busy, feedback, canFetch, canSave, reuse } = c
const editable = computed(() => props.role === 'administrator' && c.canManage.value)
const readonlyModel = computed(() => state.value.connection?.defaultModel ?? '未设置')

const ERRORS: Record<ModelConnectionErrorKind, string> = {
  unauthorized: '登录已失效，请重新登录。',
  forbidden: '当前账号没有管理模型连接的权限。',
  destination_not_allowed: '这个 API 地址不在获准的目标范围内。',
  invalid_input: '地址或令牌格式不被接受，请检查后再试。',
  model_not_available: '上游没有返回这个模型，请重新获取模型。',
  token_required_for_address: '换了地址，需要为新地址重新输入令牌。',
  version_conflict: '连接已被其他改动更新，本次没有写入。请点刷新重新读取后再试。',
  provider_auth_failed: '上游拒绝了这个令牌，请检查令牌。',
  provider_unavailable: '上游暂时无法访问，请稍后再试。',
  unavailable: '连接服务不可用。请在 API 服务环境中核对 API_MANGER_AGENT_MODEL_ALLOWED_BASES（精确基址白名单）、API_MANGER_AGENT_MODEL_KEYS_FILE（独立密钥文件）和迁移 242，重启 API 后刷新。',
  rate_limited: '请求过于频繁，请稍后再试。',
  invalid_response: '服务端返回的格式与约定不符，已拒绝显示。',
  failed: '服务端未能完成这次请求，请稍后再试。',
  network: '无法连接服务端。',
  timeout: '服务端响应超时，请稍后再试。',
  cancelled: '请求已中断。',
  unknown_write: '保存结果未知，请点刷新重新读取核对，不要重复提交。',
}

const note = computed(() => {
  const f = feedback.value
  if (f === null) return null
  if (f.kind === 'saved') return { text: '已保存', tone: 'ok' }
  if (f.kind === 'models') return { text: f.count > 0 ? `已获取 ${f.count} 个模型` : '上游没有返回可用模型', tone: 'info' }
  if (f.kind === 'address_changed') return { text: '地址已更改，请输入新令牌并重新获取模型', tone: 'info' }
  return { text: ERRORS[f.error], tone: 'warn' }
})

function onModel(event: Event) {
  c.selectModel((event.target as HTMLSelectElement).value)
}

// 已保存的默认模型交给工作台，聊天输入框的控制行据此显示；权限丢失时清除。
watch(
  () => state.value.connection,
  (connection) => {
    if (connection) emit('default-model', connection.defaultModel)
    else if (state.value.phase === 'error') emit('default-model', null)
  },
)
</script>

<template>
  <section class="min-w-0 rounded-lg border bg-card p-4" aria-labelledby="model-connection-heading" data-testid="model-connection">
    <div class="mb-3 flex flex-wrap items-center gap-2">
      <Box class="size-4 text-muted-foreground" aria-hidden="true" />
      <h3 id="model-connection-heading" class="text-sm font-semibold">模型连接</h3>
      <Badge :variant="state.connection?.configured ? 'success' : 'neutral'" role="status" data-testid="model-connection-status">
        {{ state.connection?.configured ? '已配置' : state.connection ? '未配置' : '状态未知' }}
      </Badge>
      <HelpTip label="模型连接">令牌只发往本系统服务端，不会保存在浏览器，保存后也不会再显示。换了地址需要重新输入令牌并获取模型。</HelpTip>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        class="ml-auto w-9 px-0"
        aria-label="刷新模型连接"
        title="刷新"
        :disabled="state.phase === 'loading' || busy.saving || busy.fetching"
        data-testid="model-connection-refresh"
        @click="c.refresh()"
      >
        <RefreshCw :class="state.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
      </Button>
    </div>

    <p v-if="state.phase === 'loading' && !state.connection" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="model-connection-loading">
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      正在读取模型连接…
    </p>
    <p v-if="state.phase === 'error' && state.error !== 'unavailable'" role="alert" class="mb-2 flex items-start gap-2 text-xs text-warning" data-testid="model-connection-error">
      <TriangleAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
      {{ ERRORS[state.error ?? 'failed'] }}
    </p>
    <Alert v-if="state.phase === 'error' && state.error === 'unavailable'" variant="warning" role="status" data-testid="model-connection-installation-help">
      <TriangleAlert class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
      <div class="grid min-w-0 gap-1">
        <p>模型连接服务未就绪；不影响此处的其他全局设置。</p>
        <p class="text-xs">部署须包含模型连接路由、迁移 242、API 地址白名单和服务身份可读的独立密钥文件。请确认当前 API 包与包外配置一致，修复后重新读取。</p>
        <p v-if="props.role !== 'administrator'" class="text-xs">请联系部署管理员核对配置；当前账号不能管理全局密钥。</p>
        <Button v-if="editable" type="button" size="sm" variant="outline" class="mt-1 w-fit" :disabled="busy.saving || busy.fetching" @click="c.refresh()"><RefreshCw aria-hidden="true" />重试读取</Button>
        <Button type="button" size="sm" variant="ghost" class="w-fit" @click="emit('dismiss-unavailable')">知道了</Button>
      </div>
    </Alert>

    <p class="mb-3 text-xs text-muted-foreground">OpenAI 兼容接口。聊天咨询还需单独启用 API_MANGER_OPS_CONSULTATION_ENABLED 并登记可读证据目标；保存连接不会更改审批权限或执行任何业务操作。</p>
    <template v-if="state.connection">
      <p class="mb-2 text-sm">当前默认模型：{{ readonlyModel }}</p>
      <div v-if="editable" class="space-y-3" data-testid="model-connection-form">
        <div class="space-y-1.5">
          <Label for="model-base-url">API 地址</Label>
          <Input id="model-base-url" type="text" inputmode="url" spellcheck="false" autocomplete="off" placeholder="https://api.example.com/v1" :model-value="draft.baseUrl" :disabled="busy.saving" @update:model-value="c.setBaseUrl($event)" />
        </div>
        <div class="space-y-1.5">
          <Label for="model-token">API 令牌</Label>
          <Input id="model-token" type="password" spellcheck="false" autocomplete="new-password" :placeholder="reuse ? '已保存 · 可留空复用' : '粘贴 API 令牌'" :model-value="draft.token" :disabled="busy.saving" @update:model-value="c.setToken($event)" />
        </div>
        <div class="space-y-1.5">
          <Label for="model-select">默认模型</Label>
          <div class="flex items-stretch gap-2">
            <select id="model-select" class="min-h-11 min-w-0 flex-1 rounded-md border border-input bg-card px-3 text-sm text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:cursor-not-allowed disabled:opacity-60" :disabled="draft.models.length === 0 || busy.saving" :value="draft.model" data-testid="model-select" @change="onModel">
              <option value="">{{ draft.models.length > 0 ? '选择一个模型' : (state.connection.defaultModel ?? '先获取模型') }}</option>
              <option v-for="model in draft.models" :key="model" :value="model">{{ model }}</option>
            </select>
            <Button type="button" variant="outline" class="shrink-0" :disabled="!canFetch" data-testid="model-fetch" @click="c.fetchModels()">
              <LoaderCircle v-if="busy.fetching" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
              <RefreshCw v-else aria-hidden="true" />
              获取模型
            </Button>
          </div>
        </div>
        <div class="flex items-center justify-between gap-3 border-t pt-3">
          <p role="status" class="flex min-h-5 min-w-0 items-center gap-1.5 text-xs" :class="note?.tone === 'warn' ? 'text-warning' : 'text-muted-foreground'" data-testid="model-feedback">
            <CircleCheck v-if="note?.tone === 'ok'" class="size-4 shrink-0 text-primary" aria-hidden="true" />
            <TriangleAlert v-else-if="note?.tone === 'warn'" class="size-4 shrink-0" aria-hidden="true" />
            <span v-if="note">{{ note.text }}</span>
          </p>
          <Button type="button" class="shrink-0" :disabled="!canSave" data-testid="model-save" @click="c.save()">
            <LoaderCircle v-if="busy.saving" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
            保存
          </Button>
        </div>
      </div>
      <p v-else class="text-sm" data-testid="model-connection-readonly">
        默认模型：<span class="font-medium">{{ readonlyModel }}</span>
        <span class="mt-1 block text-xs text-muted-foreground">只有获准的管理员可以修改连接。</span>
      </p>
    </template>
  </section>
</template>
