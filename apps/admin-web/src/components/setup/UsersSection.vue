<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref } from 'vue'
import { KeyRound, Plus, Power, Save } from '@lucide/vue'
import { SETUP_ROLES, type SetupCommand, type SetupRole, type SetupSnapshot, type SetupUser } from '@/api/access'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import type { SetupOutcome } from '@/composables/useAccessSetup'
import { describeSetupRole } from '@/lib/access-text'
import ConfirmDialog from './ConfirmDialog.vue'

// 人员：创建、改角色、启用/停用、重置登录密码。人员与授权是两个独立动作，授权在下方的授权区。
// 密码只存在于输入框；形成请求的同一刻清空控件，切页、关闭和卸载时也清空，不写 URL、存储或日志。
const props = defineProps<{
  ownerId?: number
  snapshot: SetupSnapshot
  locked: boolean
  run: (command: SetupCommand) => Promise<SetupOutcome>
}>()

const selectClass =
  'flex min-h-11 w-full rounded-md border border-input bg-card px-3 py-2 text-sm text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60'

const login = ref('')
const secret = ref('')
const role = ref<SetupRole>('reader')
const missing = ref<'login' | 'secret' | null>(null)
const loginInput = ref<{ $el: HTMLInputElement } | null>(null)
const secretInput = ref<{ $el: HTMLInputElement } | null>(null)

const roleDraft = ref<Record<number, SetupRole>>({})
const resetUser = ref<SetupUser | null>(null)
const resetSecret = ref('')
const resetMissing = ref(false)
const pending = ref<{ title: string; description: string; label: string; command: SetupCommand } | null>(null)

function draftRole(user: SetupUser): string {
  return roleDraft.value[user.id] ?? user.role
}

async function createUser() {
  const name = login.value.trim()
  const value = secret.value
  missing.value = !name ? 'login' : !value ? 'secret' : null
  if (missing.value) {
    const target = missing.value === 'login' ? loginInput : secretInput
    void nextTick(() => target.value?.$el.focus())
    return
  }
  // 形成请求即清空控件与草稿：失败时由管理员重新输入。
  secret.value = ''
  const result = await props.run({
    command: 'create_user',
    expected_version: 0,
    login: name,
    password: value,
    role: role.value,
  })
  if (result.ok) login.value = ''
}

function saveRole(user: SetupUser) {
  const next = draftRole(user) as SetupRole
  void props.run({ command: 'update_user', expected_version: user.version, user_id: user.id, role: next, enabled: user.enabled })
}

function toggleUser(user: SetupUser) {
  const command: SetupCommand = {
    command: 'update_user',
    expected_version: user.version,
    user_id: user.id,
    role: user.role as SetupRole,
    enabled: !user.enabled,
  }
  if (!user.enabled) {
    void props.run(command)
    return
  }
  pending.value = {
    title: '停用这个人员？',
    description: `${user.login}（ID ${user.id}）停用后，已有浏览器会话立即失效，授权记录保留且仍可撤回。系统必须保留至少一位启用的安装管理员。`,
    label: '停用人员',
    command,
  }
}

function confirmPending() {
  const item = pending.value
  pending.value = null
  if (item) void props.run(item.command)
}

function closeReset() {
  resetSecret.value = ''
  resetMissing.value = false
  resetUser.value = null
}

function submitReset() {
  const user = resetUser.value
  const value = resetSecret.value
  resetMissing.value = value === ''
  if (!user || resetMissing.value) return
  // 形成请求即清空并关闭，密码不留在应用状态里。
  closeReset()
  void props.run({ command: 'reset_password', expected_version: user.version, user_id: user.id, password: value })
}

onBeforeUnmount(() => {
  secret.value = ''
  resetSecret.value = ''
})
</script>

<template>
  <div class="space-y-5">
    <form v-if="!ownerId" class="grid gap-3 rounded-lg border bg-card p-4 sm:grid-cols-2" novalidate @submit.prevent="createUser">
      <h3 class="text-sm font-semibold sm:col-span-2">创建人员</h3>
      <div class="space-y-1.5">
        <Label for="setup-user-login">登录名</Label>
        <Input id="setup-user-login" ref="loginInput" v-model="login" maxlength="64" autocomplete="off" autocapitalize="none" spellcheck="false" :aria-invalid="missing === 'login' ? 'true' : undefined" aria-describedby="setup-user-hint" />
      </div>
      <div class="space-y-1.5">
        <Label for="setup-user-secret">初始密码</Label>
        <Input id="setup-user-secret" ref="secretInput" v-model="secret" type="password" maxlength="1024" autocomplete="new-password" :aria-invalid="missing === 'secret' ? 'true' : undefined" aria-describedby="setup-user-hint" />
      </div>
      <div class="space-y-1.5">
        <Label for="setup-user-role">角色</Label>
        <select id="setup-user-role" v-model="role" :class="selectClass">
          <option v-for="item in SETUP_ROLES" :key="item" :value="item">{{ describeSetupRole(item) }}</option>
        </select>
      </div>
      <p id="setup-user-hint" class="self-end text-xs" :class="missing ? 'text-danger' : 'text-muted-foreground'">
        {{ missing === 'login' ? '请输入登录名。' : missing === 'secret' ? '请输入初始密码。' : '登录名为小写字母、数字、点、横线或下划线；创建后还需在授权区单独授予实例权限。' }}
      </p>
      <div class="sm:col-span-2">
        <Button type="submit" :disabled="locked">
          <Plus aria-hidden="true" />
          创建人员
        </Button>
      </div>
    </form>

    <ul class="space-y-3">
      <li v-for="user in snapshot.users.filter(item => !ownerId || item.id === ownerId)" :key="user.id" class="rounded-lg border bg-card p-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div class="min-w-0">
            <p class="break-all font-medium">{{ user.login }}</p>
            <p v-if="!ownerId" class="mt-0.5 text-xs text-muted-foreground">ID {{ user.id }} · {{ describeSetupRole(user.role) }} · 版本 {{ user.version }}</p>
          </div>
          <Badge :variant="user.enabled ? 'success' : 'neutral'">{{ user.enabled ? '已启用' : '已停用' }}</Badge>
        </div>
        <div class="mt-3 flex flex-wrap items-end gap-2">
          <div v-if="!ownerId" class="min-w-40 space-y-1">
            <Label :for="`setup-role-${user.id}`" class="text-xs">角色（{{ user.login }}）</Label>
            <select :id="`setup-role-${user.id}`" :value="draftRole(user)" :class="selectClass" @change="roleDraft[user.id] = ($event.target as HTMLSelectElement).value as SetupRole">
              <option v-for="item in SETUP_ROLES" :key="item" :value="item">{{ describeSetupRole(item) }}</option>
            </select>
          </div>
          <Button v-if="!ownerId" size="sm" variant="outline" :disabled="locked || draftRole(user) === user.role" :aria-label="`保存 ${user.login} 的角色`" @click="saveRole(user)">
            <Save aria-hidden="true" />
            保存角色
          </Button>
          <Button v-if="!ownerId" size="sm" variant="outline" :disabled="locked" :aria-label="`${user.enabled ? '停用' : '启用'}人员 ${user.login}`" @click="toggleUser(user)">
            <Power aria-hidden="true" />
            {{ user.enabled ? '停用' : '启用' }}
          </Button>
          <Button size="sm" variant="ghost" :disabled="locked" :aria-label="`重置 ${user.login} 的登录密码`" @click="resetUser = user">
            <KeyRound aria-hidden="true" />
            重置密码
          </Button>
        </div>
      </li>
    </ul>

    <Dialog :open="resetUser !== null" @update:open="!$event && closeReset()">
      <DialogContent class="p-5">
        <DialogTitle>重置登录密码</DialogTitle>
        <DialogDescription v-if="ownerId" class="mt-2">修改后需要用新密码重新登录。</DialogDescription>
        <DialogDescription v-else class="mt-2">为 {{ resetUser?.login }}（ID {{ resetUser?.id }}）设置新密码。提交后该人员已有会话立即失效，旧密码不能取回。</DialogDescription>
        <form class="mt-4 space-y-3" novalidate @submit.prevent="submitReset">
          <div class="space-y-1.5">
            <Label for="setup-reset-secret">新密码</Label>
            <Input id="setup-reset-secret" v-model="resetSecret" type="password" maxlength="1024" autocomplete="new-password" :aria-invalid="resetMissing ? 'true' : undefined" />
            <p v-if="resetMissing" class="text-xs text-danger">请输入新密码。</p>
          </div>
          <div class="flex flex-wrap justify-end gap-2">
            <Button type="button" variant="outline" @click="closeReset">取消</Button>
            <Button type="submit" :disabled="locked">重置密码</Button>
          </div>
        </form>
      </DialogContent>
    </Dialog>

    <ConfirmDialog :open="pending !== null" :title="pending?.title ?? ''" :description="pending?.description ?? ''" :confirm-label="pending?.label ?? '确认'" :busy="locked" @update:open="!$event && (pending = null)" @confirm="confirmPending" />
  </div>
</template>
