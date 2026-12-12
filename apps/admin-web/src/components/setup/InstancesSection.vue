<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { Plus, Power } from '@lucide/vue'
import type { SetupCommand, SetupInstance, SetupSnapshot, SetupTarget } from '@/api/access'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import type { SetupOutcome } from '@/composables/useAccessSetup'
import { instanceLabel } from '@/lib/access-text'
import ConfirmDialog from './ConfirmDialog.vue'

// 实例与目标。登记实例与取得业务权限是两件事：这里只创建对象，授权在“人员与授权”。
// 同名实例用服务端稳定键与对象 ID 辨认；名称只是显示文案，不当身份。
const props = defineProps<{
  snapshot: SetupSnapshot
  locked: boolean
  run: (command: SetupCommand) => Promise<SetupOutcome>
}>()

const name = ref('')
const missing = ref(false)
const nameInput = ref<{ $el: HTMLInputElement } | null>(null)
const pending = ref<{ title: string; description: string; label: string; command: SetupCommand } | null>(null)

const duplicated = computed(() => {
  const counts = new Map<string, number>()
  for (const item of props.snapshot.instances) {
    counts.set(item.display_name, (counts.get(item.display_name) ?? 0) + 1)
  }
  return new Set([...counts].filter(([, n]) => n > 1).map(([key]) => key))
})

function targetsOf(instance: SetupInstance): SetupTarget[] {
  return props.snapshot.targets.filter((target) => target.instance_id === instance.id)
}

async function createInstance() {
  const value = name.value.trim()
  missing.value = value === ''
  if (missing.value) {
    void nextTick(() => nameInput.value?.$el.focus())
    return
  }
  const result = await props.run({ command: 'create_instance', expected_version: 0, display_name: value })
  if (result.ok) name.value = ''
}

function toggleInstance(instance: SetupInstance) {
  const command: SetupCommand = {
    command: 'update_instance',
    expected_version: instance.version,
    instance_id: instance.id,
    enabled: !instance.enabled,
  }
  if (!instance.enabled) {
    void props.run(command)
    return
  }
  pending.value = {
    title: '停用这个实例？',
    description: `${instanceLabel(instance)} 停用后，服务端会拒绝它上面的业务操作；已有授权不会被删除，仍可撤回。`,
    label: '停用实例',
    command,
  }
}

function createTarget(instance: SetupInstance) {
  void props.run({ command: 'create_target', expected_version: instance.version, instance_id: instance.id })
}

function toggleTarget(target: SetupTarget) {
  const command: SetupCommand = {
    command: 'update_target',
    expected_version: target.version,
    target_id: target.id,
    enabled: !target.enabled,
  }
  if (!target.enabled) {
    void props.run(command)
    return
  }
  pending.value = {
    title: '停用这个目标？',
    description: `目标 ID ${target.id} 停用后，依赖它的用途授权不再生效；授权记录保留，仍可撤回。`,
    label: '停用目标',
    command,
  }
}

function confirm() {
  const item = pending.value
  pending.value = null
  if (item) void props.run(item.command)
}
</script>

<template>
  <div class="space-y-5">
    <form class="flex flex-wrap items-end gap-3 rounded-lg border bg-card p-4" novalidate @submit.prevent="createInstance">
      <div class="min-w-56 flex-1 space-y-1.5">
        <Label for="setup-instance-name">实例名称</Label>
        <Input
          id="setup-instance-name"
          ref="nameInput"
          v-model="name"
          maxlength="120"
          autocomplete="off"
          :aria-invalid="missing ? 'true' : undefined"
          :aria-describedby="missing ? 'setup-instance-name-hint' : undefined"
        />
        <p id="setup-instance-name-hint" class="text-xs" :class="missing ? 'text-danger' : 'text-muted-foreground'">
          {{ missing ? '请输入实例名称。' : '名称只是显示文案，允许同名；服务端会分配 ID 与稳定键。' }}
        </p>
      </div>
      <Button type="submit" :disabled="locked">
        <Plus aria-hidden="true" />
        登记实例
      </Button>
    </form>

    <p v-if="snapshot.instances.length === 0" class="rounded-lg border bg-card p-4 text-sm text-muted-foreground">
      还没有实例。先在上面登记第一个实例，再去“人员与授权”创建人员并授予权限。
    </p>

    <ul v-else class="space-y-3">
      <li v-for="instance in snapshot.instances" :key="instance.id" class="rounded-lg border bg-card p-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div class="min-w-0">
            <p class="break-words font-medium">{{ instance.display_name }}</p>
            <p class="mt-0.5 break-all text-xs text-muted-foreground">
              ID {{ instance.id }} · 稳定键 {{ instance.stable_key ?? '未映射' }} · 版本 {{ instance.version }}
            </p>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <Badge v-if="duplicated.has(instance.display_name)" variant="warning">同名，按 ID 辨认</Badge>
            <Badge :variant="instance.enabled ? 'success' : 'neutral'">{{ instance.enabled ? '已启用' : '已停用' }}</Badge>
            <Button
              size="sm"
              variant="outline"
              :disabled="locked"
              :aria-label="`${instance.enabled ? '停用' : '启用'}实例 ID ${instance.id}`"
              @click="toggleInstance(instance)"
            >
              <Power aria-hidden="true" />
              {{ instance.enabled ? '停用' : '启用' }}
            </Button>
          </div>
        </div>

        <div class="mt-3 border-t pt-3">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <h3 class="text-sm font-semibold">目标</h3>
            <Button size="sm" variant="outline" :disabled="locked" :aria-label="`为实例 ID ${instance.id} 登记目标`" @click="createTarget(instance)">
              <Plus aria-hidden="true" />
              登记目标
            </Button>
          </div>
          <p v-if="targetsOf(instance).length === 0" class="mt-2 text-sm text-muted-foreground">还没有目标。上游用途需要先登记目标。</p>
          <ul v-else class="mt-2 space-y-2">
            <li v-for="target in targetsOf(instance)" :key="target.id" class="flex flex-wrap items-center justify-between gap-2 text-sm">
              <span>目标 ID {{ target.id }} · 版本 {{ target.version }}</span>
              <span class="flex flex-wrap items-center gap-2">
                <Badge :variant="target.enabled ? 'success' : 'neutral'">{{ target.enabled ? '已启用' : '已停用' }}</Badge>
                <Button size="sm" variant="ghost" :disabled="locked" :aria-label="`${target.enabled ? '停用' : '启用'}目标 ID ${target.id}`" @click="toggleTarget(target)">
                  {{ target.enabled ? '停用' : '启用' }}
                </Button>
              </span>
            </li>
          </ul>
        </div>
      </li>
    </ul>

    <ConfirmDialog
      :open="pending !== null"
      :title="pending?.title ?? ''"
      :description="pending?.description ?? ''"
      :confirm-label="pending?.label ?? '确认'"
      :busy="locked"
      @update:open="!$event && (pending = null)"
      @confirm="confirm"
    />
  </div>
</template>
