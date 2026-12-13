<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { KeyRound, LoaderCircle, RefreshCw, RotateCw, ShieldOff, TriangleAlert } from '@lucide/vue'
import { CREDENTIAL_PURPOSES, purposeNeedsTarget, type AccessApi, type CredentialPurpose, type SetupSnapshot } from '@/api/access'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useCredentialSlot } from '@/composables/useCredentialSlot'
import { describeAccessError, describePurpose, describeSlotStatus, describeWriteStatus, instanceLabel } from '@/lib/access-text'
import ConfirmDialog from './ConfirmDialog.vue'

// 凭据：三个用途各自独立的槽位。这里只显示存在、待配置、已撤销、验证器是否启用与必要版本；
// 不存在取回候选的途径。候选只存在于输入框，形成请求的同一刻清空控件，
// 切换槽位、切页与卸载时也清空；失败后由管理员重新输入，并先核对当前状态。
// 管理员仍须具有对应业务授权才可写凭据，最终由服务端裁决（403 原地说明）。
const props = defineProps<{ snapshot?: SetupSnapshot; downstream?: number; api?: AccessApi }>()

const selectClass =
  'flex min-h-11 w-full rounded-md border border-input bg-card px-3 py-2 text-sm text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:opacity-60'

const slot = useCredentialSlot({ api: props.api })
const { phase, meta, error, busy, recheck, failure, actions } = slot

const instanceId = ref<number | null>(props.downstream ?? null)
const purpose = ref<CredentialPurpose>(props.downstream ? 'downstream_admin' : 'upstream_admin')
const targetId = ref<number | null>(null)
const candidate = ref('')
const missing = ref(false)
const confirmRevoke = ref(false)
const candidateInput = ref<{ $el: HTMLInputElement } | null>(null)
const errorBox = ref<{ $el: HTMLElement } | null>(null)

const needsTarget = computed(() => purposeNeedsTarget(purpose.value))
const targets = computed(() => props.snapshot?.targets.filter((item) => item.instance_id === instanceId.value) ?? [])
const instance = computed(() => props.snapshot?.instances.find((item) => item.id === instanceId.value) ?? null)
const selectable = computed(() => !!props.downstream || (instance.value !== null && (!needsTarget.value || targetId.value !== null)))

const readError = computed(() => (phase.value === 'error' ? describeAccessError(error.value) : null))
const writeError = computed(() => (failure.value ? describeAccessError(failure.value) : null))
const slotLabel = computed(() => (meta.value ? describeSlotStatus(meta.value.status) : ''))
const writeLabel = computed(() => (meta.value ? describeWriteStatus(meta.value.write_status) : ''))
const replacing = computed(() => meta.value !== null && meta.value.status !== 'empty')

function clearCandidate() {
  candidate.value = ''
  missing.value = false
}

// 选择变化时清空候选并重新读取：旧槽位的迟到响应由组合式函数按选择序号丢弃。
watch([instanceId, purpose, targetId], () => {
  clearCandidate()
  if (instanceId.value !== null && selectable.value) {
    void slot.open({
      instance_id: instanceId.value,
      target_id: needsTarget.value ? targetId.value : null,
      purpose: purpose.value,
    })
  } else {
    slot.close()
  }
}, { immediate: !!props.downstream })

watch(instanceId, () => {
  targetId.value = null
})

async function submitWrite() {
  const value = candidate.value
  missing.value = value === ''
  if (missing.value) {
    void nextTick(() => candidateInput.value?.$el.focus())
    return
  }
  // 形成请求即清空控件与草稿；失败时重新输入，不保留任何重试副本。
  clearCandidate()
  const result = replacing.value ? slot.rotate(value) : slot.create(value)
  const outcome = await result
  if (!outcome.ok) void nextTick(() => errorBox.value?.$el.focus())
}

async function doRevoke() {
  confirmRevoke.value = false
  const outcome = await slot.revoke()
  if (!outcome.ok) void nextTick(() => errorBox.value?.$el.focus())
}

onBeforeUnmount(() => {
  candidate.value = ''
})
</script>

<template>
  <div class="space-y-5">
    <p v-if="!downstream && snapshot?.instances.length === 0" class="rounded-lg border bg-card p-4 text-sm text-muted-foreground">
      还没有实例。凭据按实例、用途与目标分槽位，请先登记实例并完成授权。
    </p>

    <template v-else>
      <section v-if="snapshot && !downstream" class="grid gap-3 rounded-lg border bg-card p-4 sm:grid-cols-2" aria-labelledby="setup-cred-pick">
        <h3 id="setup-cred-pick" class="text-sm font-semibold sm:col-span-2">选择凭据槽位</h3>
        <div class="space-y-1.5">
          <Label for="setup-cred-instance">实例</Label>
          <select id="setup-cred-instance" v-model="instanceId" :class="selectClass">
            <option :value="null">请选择实例</option>
            <option v-for="item in snapshot.instances" :key="item.id" :value="item.id">{{ instanceLabel(item) }}</option>
          </select>
        </div>
        <div class="space-y-1.5">
          <Label for="setup-cred-purpose">用途</Label>
          <select id="setup-cred-purpose" v-model="purpose" :class="selectClass">
            <option v-for="item in CREDENTIAL_PURPOSES" :key="item" :value="item">{{ describePurpose(item) }}</option>
          </select>
        </div>
        <div v-if="needsTarget" class="space-y-1.5">
          <Label for="setup-cred-target">所属实例的目标</Label>
          <select id="setup-cred-target" v-model="targetId" :class="selectClass" :disabled="instance === null">
            <option :value="null">请选择目标</option>
            <option v-for="item in targets" :key="item.id" :value="item.id">目标 ID {{ item.id }}{{ item.enabled ? '' : '（已停用）' }}</option>
          </select>
          <p v-if="instance && targets.length === 0" class="text-xs text-danger">该实例还没有目标，请先在“实例与目标”登记。</p>
        </div>
        <p v-else class="self-end text-xs text-muted-foreground">下游管理用途不带上游目标。</p>
        <p class="text-xs text-muted-foreground sm:col-span-2">三个用途使用不同的槽位与授权，不会互相借用。写入前需要对应的业务授权，最终由服务端裁决。</p>
      </section>

      <section v-if="selectable" class="rounded-lg border bg-card p-4" :aria-busy="phase === 'loading'" aria-labelledby="setup-cred-state">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h3 id="setup-cred-state" class="text-sm font-semibold">{{ describePurpose(purpose) }}凭据状态</h3>
          <Button size="sm" variant="outline" :disabled="busy || phase === 'loading'" @click="slot.reload()">
            <LoaderCircle v-if="phase === 'loading'" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
            <RefreshCw v-else aria-hidden="true" />
            重新读取
          </Button>
        </div>

        <p v-if="phase === 'loading'" role="status" class="mt-3 text-sm text-muted-foreground">正在读取状态…</p>

        <Alert v-else-if="readError" variant="destructive" class="mt-3">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ readError.title }}</AlertTitle>
            <AlertDescription>{{ readError.detail }}</AlertDescription>
          </div>
        </Alert>

        <template v-else-if="meta">
          <div class="mt-3 flex flex-wrap items-center gap-2">
            <Badge :variant="meta.status === 'present' ? 'success' : meta.status === 'revoked' ? 'danger' : 'warning'">
              <KeyRound aria-hidden="true" />
              {{ slotLabel }}
            </Badge>
            <Badge :variant="meta.write_status === 'enabled' ? 'success' : 'neutral'">{{ writeLabel }}</Badge>
            <span v-if="meta.reference" class="text-xs text-muted-foreground">引用 ID {{ meta.reference.id }} · 版本 {{ meta.reference.version }}</span>
          </div>
          <p class="mt-2 text-xs text-muted-foreground">
            明文不可取回；这里只显示状态。{{ meta.status === 'revoked' ? '已撤销的槽位需要用当前引用轮换并重新验证后才能恢复。' : '' }}
          </p>
          <p v-if="meta.write_status === 'validator_unconfigured'" class="mt-2 text-sm text-warning">
            验证器未启用：不能录入或轮换{{ meta.status === 'present' ? '；已有引用仍可撤销' : '' }}。
          </p>
        </template>
      </section>

      <Alert v-if="writeError" id="setup-cred-error" ref="errorBox" variant="destructive" tabindex="-1">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ writeError.title }}</AlertTitle>
          <AlertDescription>{{ writeError.detail }}</AlertDescription>
          <div v-if="recheck !== null">
            <Button size="sm" variant="outline" class="mt-2" @click="slot.reload()">重新读取当前状态</Button>
          </div>
        </div>
      </Alert>

      <form v-if="selectable && meta" class="grid gap-3 rounded-lg border bg-card p-4" novalidate @submit.prevent="submitWrite">
        <h3 class="text-sm font-semibold">{{ replacing ? '轮换凭据' : '录入凭据' }}</h3>
        <div class="space-y-1.5">
          <Label for="setup-cred-candidate">新凭据</Label>
          <Input
            id="setup-cred-candidate"
            ref="candidateInput"
            v-model="candidate"
            type="password"
            maxlength="4096"
            autocomplete="off"
            autocapitalize="none"
            spellcheck="false"
            :disabled="!(actions.create || actions.rotate)"
            :aria-invalid="missing ? 'true' : undefined"
            aria-describedby="setup-cred-hint"
          />
          <p id="setup-cred-hint" class="text-xs" :class="missing ? 'text-danger' : 'text-muted-foreground'">
            {{ missing ? '请输入新凭据。' : '提交后输入框立即清空，页面不保存也不显示它；失败时需要重新输入。' }}
          </p>
        </div>
        <div class="flex flex-wrap gap-2">
          <Button type="submit" :disabled="!(actions.create || actions.rotate)">
            <RotateCw aria-hidden="true" />
            {{ replacing ? '轮换' : '录入' }}
          </Button>
          <Button type="button" variant="outline" :disabled="!actions.revoke" @click="confirmRevoke = true">
            <ShieldOff aria-hidden="true" />
            撤销
          </Button>
        </div>
      </form>
    </template>

    <ConfirmDialog
      :open="confirmRevoke"
      title="撤销这个凭据？"
      :description="`撤销后旧引用立即失效，槽位保留撤销记录；恢复需要重新输入并以当前引用轮换。`"
      confirm-label="撤销凭据"
      :busy="busy"
      @update:open="confirmRevoke = $event"
      @confirm="doRevoke"
    />
  </div>
</template>
