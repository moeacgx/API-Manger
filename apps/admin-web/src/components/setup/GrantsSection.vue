<script setup lang="ts">
import { computed, ref } from 'vue'
import { ShieldCheck, ShieldOff } from '@lucide/vue'
import {
  CREDENTIAL_PURPOSES,
  SETUP_PERMISSIONS,
  purposeNeedsTarget,
  type CredentialPurpose,
  type SetupCommand,
  type SetupGrant,
  type SetupPermission,
  type SetupSnapshot,
} from '@/api/access'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import type { SetupOutcome } from '@/composables/useAccessSetup'
import { describePermission, describePurpose, instanceLabel } from '@/lib/access-text'
import ConfirmDialog from './ConfirmDialog.vue'

// 授权：实例授权（read / configure / approve_bind）与用途授权（按目标登记）是两个独立动作。
// 授权命令的 expected_version 是被授权人员的版本，不是会话或实例版本；409 后必须重新读取再明确提交。
// 撤回对已禁用的对象同样可用。选择只保存对象 ID 与枚举值，不含任何敏感内容。
const props = defineProps<{
  snapshot: SetupSnapshot
  locked: boolean
  run: (command: SetupCommand) => Promise<SetupOutcome>
}>()

const selectClass =
  'flex min-h-11 w-full rounded-md border border-input bg-card px-3 py-2 text-sm text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60'

const userId = ref<number | null>(null)
const instanceId = ref<number | null>(null)
const permission = ref<SetupPermission>('read')
const purpose = ref<CredentialPurpose>('upstream_admin')
const targetId = ref<number | null>(null)
const pending = ref<{ title: string; description: string; command: SetupCommand } | null>(null)

const user = computed(() => props.snapshot.users.find((item) => item.id === userId.value) ?? null)
const instance = computed(() => props.snapshot.instances.find((item) => item.id === instanceId.value) ?? null)
const needsTarget = computed(() => purposeNeedsTarget(purpose.value))
const targets = computed(() => props.snapshot.targets.filter((item) => item.instance_id === instanceId.value))
const userGrants = computed(() => props.snapshot.grants.filter((item) => item.user_id === userId.value))

const canInstance = computed(() => !props.locked && user.value !== null && instance.value !== null)
const canPurpose = computed(() => canInstance.value && (!needsTarget.value || targetId.value !== null))

function onInstanceChange() {
  // 目标属于所选实例：换实例必须重新选目标，避免跨实例引用。
  targetId.value = null
}

function instanceCommand(granted: boolean): SetupCommand | null {
  if (!user.value || !instance.value) return null
  return {
    command: 'instance_grant',
    expected_version: user.value.version,
    user_id: user.value.id,
    instance_id: instance.value.id,
    permission: permission.value,
    granted,
  }
}

function purposeCommand(granted: boolean): SetupCommand | null {
  if (!user.value || !instance.value) return null
  return {
    command: 'credential_grant',
    expected_version: user.value.version,
    user_id: user.value.id,
    instance_id: instance.value.id,
    target_id: needsTarget.value ? targetId.value : null,
    purpose: purpose.value,
    granted,
  }
}

function submit(command: SetupCommand | null, description: string) {
  if (!command) return
  if (command.command !== 'instance_grant' && command.command !== 'credential_grant') return
  if (command.granted) {
    void props.run(command)
    return
  }
  pending.value = { title: '撤回这项授权？', description, command }
}

function revokeListed(grant: SetupGrant) {
  const owner = user.value
  if (!owner) return
  const isPermission = (SETUP_PERMISSIONS as readonly string[]).includes(grant.capability)
  const command: SetupCommand = isPermission
    ? {
        command: 'instance_grant',
        expected_version: owner.version,
        user_id: owner.id,
        instance_id: grant.instance_id,
        permission: grant.capability as SetupPermission,
        granted: false,
      }
    : {
        command: 'credential_grant',
        expected_version: owner.version,
        user_id: owner.id,
        instance_id: grant.instance_id,
        target_id: grant.target_id,
        purpose: grant.capability as CredentialPurpose,
        granted: false,
      }
  submit(command, `${owner.login}（ID ${owner.id}）将失去实例 ID ${grant.instance_id} 上的「${grantLabel(grant)}」。对象已禁用时也可以撤回。`)
}

function grantLabel(grant: SetupGrant): string {
  if ((SETUP_PERMISSIONS as readonly string[]).includes(grant.capability)) {
    return describePermission(grant.capability as SetupPermission)
  }
  if ((CREDENTIAL_PURPOSES as readonly string[]).includes(grant.capability)) {
    return `${describePurpose(grant.capability as CredentialPurpose)}用途${grant.target_id === null ? '' : ` · 目标 ID ${grant.target_id}`}`
  }
  return '未知能力'
}

function confirmPending() {
  const item = pending.value
  pending.value = null
  if (item) void props.run(item.command)
}
</script>

<template>
  <div class="space-y-5">
    <p v-if="snapshot.users.length === 0 || snapshot.instances.length === 0" class="rounded-lg border bg-card p-4 text-sm text-muted-foreground">
      授权需要先有实例和人员。请先在“实例与目标”登记实例，并在上方创建人员。
    </p>

    <template v-else>
      <section class="grid gap-3 rounded-lg border bg-card p-4 sm:grid-cols-2" aria-labelledby="setup-grant-pick">
        <h3 id="setup-grant-pick" class="text-sm font-semibold sm:col-span-2">选择被授权人员与实例</h3>
        <div class="space-y-1.5">
          <Label for="setup-grant-user">人员</Label>
          <select id="setup-grant-user" v-model="userId" :class="selectClass">
            <option :value="null">请选择人员</option>
            <option v-for="item in snapshot.users" :key="item.id" :value="item.id">{{ item.login }}（ID {{ item.id }}）</option>
          </select>
        </div>
        <div class="space-y-1.5">
          <Label for="setup-grant-instance">实例</Label>
          <select id="setup-grant-instance" v-model="instanceId" :class="selectClass" @change="onInstanceChange">
            <option :value="null">请选择实例</option>
            <option v-for="item in snapshot.instances" :key="item.id" :value="item.id">{{ instanceLabel(item) }}</option>
          </select>
        </div>
        <p class="text-xs text-muted-foreground sm:col-span-2">
          授权版本取自被授权人员{{ user ? `（当前 v${user.version}）` : '' }}；该人员任一授权变化都会更新它。出现 409 时请重新读取后再明确提交，页面不会自动重试。
        </p>
      </section>

      <section class="grid gap-3 rounded-lg border bg-card p-4 sm:grid-cols-2" aria-labelledby="setup-grant-instance-title">
        <h3 id="setup-grant-instance-title" class="text-sm font-semibold sm:col-span-2">实例授权</h3>
        <div class="space-y-1.5">
          <Label for="setup-grant-permission">权限</Label>
          <select id="setup-grant-permission" v-model="permission" :class="selectClass">
            <option v-for="item in SETUP_PERMISSIONS" :key="item" :value="item">{{ describePermission(item) }}</option>
          </select>
        </div>
        <div class="flex flex-wrap items-end gap-2">
          <Button :disabled="!canInstance" @click="submit(instanceCommand(true), '')">
            <ShieldCheck aria-hidden="true" />
            授予权限
          </Button>
          <Button variant="outline" :disabled="!canInstance" @click="submit(instanceCommand(false), `${user?.login}将失去所选实例上的「${describePermission(permission)}」。`)">
            <ShieldOff aria-hidden="true" />
            撤回权限
          </Button>
        </div>
      </section>

      <section class="grid gap-3 rounded-lg border bg-card p-4 sm:grid-cols-2" aria-labelledby="setup-grant-purpose-title">
        <h3 id="setup-grant-purpose-title" class="text-sm font-semibold sm:col-span-2">用途授权</h3>
        <div class="space-y-1.5">
          <Label for="setup-grant-purpose">用途</Label>
          <select id="setup-grant-purpose" v-model="purpose" :class="selectClass" @change="targetId = null">
            <option v-for="item in CREDENTIAL_PURPOSES" :key="item" :value="item">{{ describePurpose(item) }}</option>
          </select>
        </div>
        <div v-if="needsTarget" class="space-y-1.5">
          <Label for="setup-grant-target">所属实例的目标</Label>
          <select id="setup-grant-target" v-model="targetId" :class="selectClass" :disabled="instance === null">
            <option :value="null">请选择目标</option>
            <option v-for="item in targets" :key="item.id" :value="item.id">目标 ID {{ item.id }}{{ item.enabled ? '' : '（已停用）' }}</option>
          </select>
          <p v-if="instance && targets.length === 0" class="text-xs text-danger">该实例还没有目标，请先在“实例与目标”登记。</p>
        </div>
        <p v-else class="self-end text-xs text-muted-foreground">下游管理用途不带上游目标。</p>
        <div class="flex flex-wrap gap-2 sm:col-span-2">
          <Button :disabled="!canPurpose" @click="submit(purposeCommand(true), '')">
            <ShieldCheck aria-hidden="true" />
            授予用途
          </Button>
          <Button variant="outline" :disabled="!canPurpose" @click="submit(purposeCommand(false), `${user?.login}将失去所选实例上的「${describePurpose(purpose)}」用途授权。`)">
            <ShieldOff aria-hidden="true" />
            撤回用途
          </Button>
        </div>
      </section>

      <section class="rounded-lg border bg-card p-4" aria-labelledby="setup-grant-list-title">
        <h3 id="setup-grant-list-title" class="text-sm font-semibold">当前授权</h3>
        <p v-if="user === null" class="mt-2 text-sm text-muted-foreground">选择人员后显示该人员已有的授权。</p>
        <p v-else-if="userGrants.length === 0" class="mt-2 text-sm text-muted-foreground">{{ user.login }} 还没有任何授权。</p>
        <ul v-else class="mt-2 space-y-2">
          <li v-for="(grant, index) in userGrants" :key="`${grant.instance_id}-${grant.target_id}-${grant.capability}-${index}`" class="flex flex-wrap items-center justify-between gap-2 text-sm">
            <span class="min-w-0 break-words">实例 ID {{ grant.instance_id }} · {{ grantLabel(grant) }}</span>
            <span class="flex items-center gap-2">
              <Badge variant="success">已授予</Badge>
              <Button size="sm" variant="ghost" :disabled="locked" :aria-label="`撤回 ${user.login} 在实例 ID ${grant.instance_id} 上的${grantLabel(grant)}`" @click="revokeListed(grant)">撤回</Button>
            </span>
          </li>
        </ul>
      </section>
    </template>

    <ConfirmDialog :open="pending !== null" :title="pending?.title ?? ''" :description="pending?.description ?? ''" confirm-label="撤回授权" :busy="locked" @update:open="!$event && (pending = null)" @confirm="confirmPending" />
  </div>
</template>
