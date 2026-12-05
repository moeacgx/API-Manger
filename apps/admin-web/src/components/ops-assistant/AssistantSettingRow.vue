<script setup lang="ts">
import { computed, ref } from 'vue'
import { LoaderCircle, ShieldAlert, TriangleAlert } from '@lucide/vue'
import type { AgentSetting, PreviewTtlMinutes } from '@/api/ops-agent-contract'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Label } from '@/components/ui/label'
import type { SaveState } from '@/composables/useAgentSettings'
import { describeAgentError } from './agent-format'

// 单个获准实例：先显示服务端报告的真实开关、期限与版本；只有管理员且 can_manage 才出现编辑控件。
// 保存成功以后端回执为准（父级用新 revision 重新挂载本行），失败/冲突/未知结果不覆盖旧值。

const props = defineProps<{ setting: AgentSetting; editable: boolean; save: SaveState }>()
const emit = defineEmits<{ save: [enabled: boolean, ttl: PreviewTtlMinutes] }>()

const enabled = ref(props.setting.enabled)
const ttl = ref<PreviewTtlMinutes>(props.setting.previewTtlMinutes)

const dirty = computed(
  () => enabled.value !== props.setting.enabled || ttl.value !== props.setting.previewTtlMinutes,
)
const saving = computed(() => props.save.saving)
const noticeCopy = computed(() => describeAgentError(props.save.error))

const NOTICE: Record<string, string> = {
  conflict: '设置已被其他改动更新，本次没有写入。请刷新后按最新版本重试。',
  unknown: '写入结果未知，未覆盖当前显示的旧值。请刷新核对服务端回执。',
  forbidden: '服务端拒绝了这次配置；该实例或账号没有写权限。',
  unavailable: '该实例未开通或服务暂时不可用，本次没有写入。',
  invalid: '服务端不接受这次配置值，本次没有写入。',
}
</script>

<template>
  <article class="min-w-0 space-y-3 rounded-lg border bg-card p-4" data-testid="agent-setting" :data-instance="setting.instanceId">
    <header class="flex flex-wrap items-start justify-between gap-2">
      <div class="min-w-0">
        <h3 class="truncate text-sm font-medium">{{ setting.instanceLabel }}</h3>
        <p class="text-xs text-muted-foreground">实例 {{ setting.instanceId }} · 配置版本 r{{ setting.revision }}</p>
      </div>
      <div class="flex flex-wrap items-center gap-1.5">
        <Badge :variant="setting.enabled ? 'success' : 'neutral'">{{ setting.enabled ? '审批已开启' : '审批已关闭' }}</Badge>
        <Badge :variant="setting.canManage ? 'neutral' : 'warning'">{{ setting.canManage ? '可管理' : '只读' }}</Badge>
      </div>
    </header>

    <dl class="grid gap-1.5 text-xs sm:grid-cols-[7rem_minmax(0,1fr)]">
      <dt class="text-muted-foreground">预览有效期</dt>
      <dd>{{ setting.previewTtlMinutes }} 分钟</dd>
      <dt class="text-muted-foreground">可读范围</dt>
      <dd>仅该获准实例下已有待确认任务；不包含其他实例或目录试测 selector。</dd>
    </dl>

    <template v-if="editable">
      <div class="flex flex-wrap items-center justify-between gap-3 border-t pt-3">
        <div class="flex items-center gap-2">
          <Checkbox :id="`agent-enabled-${setting.instanceId}`" v-model="enabled" :disabled="saving" />
          <Label :for="`agent-enabled-${setting.instanceId}`" class="text-xs">允许此实例使用审批预览</Label>
        </div>
        <div class="flex items-center gap-2">
          <Label :for="`agent-ttl-${setting.instanceId}`" class="text-xs">预览期限</Label>
          <select
            :id="`agent-ttl-${setting.instanceId}`"
            v-model.number="ttl"
            :disabled="saving"
            class="rounded-md border bg-card px-2 py-1.5 text-xs focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          >
            <option :value="15">15 分钟</option>
            <option :value="30">30 分钟</option>
            <option :value="60">60 分钟</option>
          </select>
        </div>
      </div>
      <div class="flex flex-wrap items-center gap-2">
        <Button type="button" size="sm" :disabled="!dirty || saving" data-testid="agent-setting-save" @click="emit('save', enabled, ttl)">
          <LoaderCircle v-if="saving" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
          保存到服务端
        </Button>
        <span v-if="dirty && !saving" class="text-[11px] text-warning">有未保存的更改</span>
        <span v-else class="text-[11px] text-muted-foreground">保存成功后以服务端回执更新版本。</span>
      </div>
    </template>
    <p v-else class="border-t pt-3 text-[11px] leading-5 text-muted-foreground" data-testid="agent-setting-readonly">
      只读：需要管理员角色且该实例的 can_manage 为真才能编辑；服务端仍会独立裁决。
    </p>

    <p
      v-if="save.notice"
      class="flex items-start gap-2 rounded-md border border-warning/40 bg-warning-soft p-2 text-[11px] leading-5 text-warning"
      data-testid="agent-setting-notice"
    >
      <TriangleAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
      {{ NOTICE[save.notice] }}
    </p>
    <p
      v-else-if="save.error && !save.saving"
      class="flex items-start gap-2 rounded-md border border-warning/40 bg-warning-soft p-2 text-[11px] leading-5 text-warning"
      data-testid="agent-setting-error"
    >
      <ShieldAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
      {{ noticeCopy.title }}：{{ noticeCopy.detail }}
    </p>
  </article>
</template>
