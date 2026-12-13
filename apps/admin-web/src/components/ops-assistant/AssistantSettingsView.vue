<script setup lang="ts">
import { computed, onActivated, onDeactivated, ref } from 'vue'
import { ChevronRight, LoaderCircle, RefreshCw, ShieldAlert, ShieldCheck, TriangleAlert } from '@lucide/vue'
import type { ModelConnectionApi } from '@/api/agent-model-connection'
import type { OpsAgentApi } from '@/api/ops-agent'
import { OpsAgentApiError, type PreviewTtlMinutes } from '@/api/ops-agent-contract'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { useAgentSettings } from '@/composables/useAgentSettings'
import AssistantModelConnection from './AssistantModelConnection.vue'
import AssistantSettingRow from './AssistantSettingRow.vue'
import { describeAgentError } from './agent-format'

// Agent 设置：第一块是「模型连接」（只给获准管理员编辑）；既有的审批开关与预览期限收进默认收起的「操作审批」。
// 固定审批门禁是只读说明，不能在这里改成直接执行，也不提供任意工具开关或知识写入。
// 审批设置按获准实例展示服务端报告的范围、开关与有效期；写控件只为管理员且 can_manage 出现。

const props = withDefaults(defineProps<{ role?: string; api?: OpsAgentApi; modelConnectionApi?: ModelConnectionApi }>(), {
  role: 'reader',
})
const emit = defineEmits<{ 'default-model': [model: string | null]; 'dismiss-unavailable': [] }>()

const { settings, saves, refresh, save, reset } = useAgentSettings({ api: props.api })

const admin = computed(() => props.role === 'administrator')
const errorCopy = computed(() => describeAgentError(settings.value.error))
const forbidden = computed(
  () => settings.value.error instanceof OpsAgentApiError && settings.value.error.kind === 'forbidden',
)
const pending = ref(false)

async function onSave(instanceId: string, enabled: boolean, ttl: PreviewTtlMinutes) {
  pending.value = true
  try {
    await save(instanceId, enabled, ttl)
  } finally {
    pending.value = false
  }
}

let deactivatedOnce = false
onDeactivated(() => {
  deactivatedOnce = true
  reset()
})
onActivated(() => {
  if (!deactivatedOnce) return
  deactivatedOnce = false
  void refresh()
})
</script>

<template>
  <section class="min-w-0 space-y-4" aria-labelledby="agent-settings-heading" data-testid="agent-settings">
    <h2 id="agent-settings-heading" class="sr-only">Agent 设置</h2>

    <div class="flex items-center gap-2"><h3 class="text-sm font-semibold">模型连接</h3><HelpTip label="模型连接">个人安装级 OpenAI 兼容模型。咨询服务另受自身开关和证据权限约束。</HelpTip></div>
    <AssistantModelConnection :role="props.role" :api="props.modelConnectionApi" @default-model="emit('default-model', $event)" @dismiss-unavailable="emit('dismiss-unavailable')" />

    <details class="group rounded-lg border bg-card px-4" data-testid="agent-approval-settings">
      <summary class="flex min-h-11 cursor-pointer list-none items-center gap-2 text-sm font-medium [&::-webkit-details-marker]:hidden">
        <ShieldCheck class="size-4 text-muted-foreground" aria-hidden="true" />
        操作审批与实例开关
        <ChevronRight class="ml-auto size-4 text-muted-foreground transition-transform group-open:rotate-90 motion-reduce:transition-none" aria-hidden="true" />
      </summary>

      <div class="min-w-0 space-y-4 pb-4">
        <div class="flex flex-wrap items-start justify-between gap-2">
          <p class="text-xs text-muted-foreground">按获准实例显示服务端报告的开关与预览期限；保存以服务端回执为准。</p>
          <Button variant="outline" size="sm" :disabled="settings.phase === 'loading' || pending" @click="refresh()">
            <RefreshCw :class="settings.phase === 'loading' ? 'animate-spin motion-reduce:animate-none' : ''" aria-hidden="true" />
            刷新
          </Button>
        </div>

        <Alert variant="warning" data-testid="agent-settings-gates">
          <ShieldCheck class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid min-w-0 gap-1">
            <AlertTitle>固定审批门禁（只读，不能在此变更）</AlertTitle>
            <AlertDescription>
              <span class="mb-1 flex flex-wrap gap-1.5">
                <Badge variant="neutral">仅已有待确认任务</Badge>
                <Badge variant="warning">必须管理员审批</Badge>
              </span>
              任何写入都必须由<strong>管理员明确审批</strong>；当前不开放知识写入、对话持久化或外部 Agent 开关，
              也不授权新实例或直接写入。
            </AlertDescription>
          </div>
        </Alert>

        <p v-if="settings.phase === 'loading'" role="status" class="flex items-center gap-2 text-sm text-muted-foreground" data-testid="agent-settings-loading">
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取实例设置…
        </p>

        <Alert v-else-if="settings.phase === 'error'" :variant="forbidden ? 'destructive' : 'warning'" data-testid="agent-settings-error">
          <ShieldAlert v-if="forbidden" class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <TriangleAlert v-else class="mt-0.5 size-5 shrink-0" aria-hidden="true" />
          <div class="grid min-w-0 gap-1">
            <AlertTitle>{{ errorCopy.title }}</AlertTitle>
            <AlertDescription>{{ errorCopy.detail }}</AlertDescription>
            <div v-if="!forbidden && errorCopy.retryable" class="mt-2">
              <Button variant="outline" size="sm" @click="refresh()">重试</Button>
            </div>
          </div>
        </Alert>

        <template v-else>
          <div class="flex flex-wrap items-center gap-2">
            <p class="text-xs text-muted-foreground" data-testid="agent-settings-count">
              已读取 {{ settings.items.length }} 个获准实例{{ settings.truncated ? '（仍有更多实例未返回）' : '' }}
            </p>
            <Badge v-if="!admin" variant="neutral">当前角色只读</Badge>
          </div>
          <p v-if="settings.items.length === 0" class="rounded-md border border-dashed p-4 text-sm text-muted-foreground" data-testid="agent-settings-empty">
            暂无可查看的操作审批设置。模型连接可独立管理。
          </p>
          <div v-else class="grid gap-3">
            <AssistantSettingRow
              v-for="item in settings.items"
              :key="`${item.instanceId}:${item.revision}`"
              :setting="item"
              :editable="admin && item.canManage"
              :save="saves[item.instanceId] ?? { saving: false, notice: null, error: null }"
              @save="(enabled, ttl) => onSave(item.instanceId, enabled, ttl)"
            />
          </div>
        </template>
      </div>
    </details>
  </section>
</template>
