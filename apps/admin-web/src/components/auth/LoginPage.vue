<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { Eye, EyeOff, Info, LoaderCircle, LogIn, TriangleAlert } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import type { AnonymousReason, LoginStatus } from '@/composables/useSession'
import { describeLoginError } from '@/lib/auth-text'
import AuthLayout from './AuthLayout.vue'

const props = defineProps<{
  status: LoginStatus
  reason: AnonymousReason
  initializing?: boolean
  creating?: boolean
  creationError?: string
}>()
const emit = defineEmits<{
  submit: [login: string, secret: string]
  create: [login: string, secret: string, confirmation: string]
  cancel: []
  health: []
}>()

// 账号与密码只存在于本组件的输入框里：不写存储、不进 URL、不进日志。
// 提交的同时清空密码框，密码只随 submit 事件交给会话层这一次调用。
const account = ref('')
const secret = ref('')
const confirmation = ref('')
const confirmationInput = ref<{ $el: HTMLInputElement } | null>(null)
const mismatch = ref(false)
const reveal = ref(false)
const missing = ref<'login' | 'secret' | null>(null)

const accountInput = ref<{ $el: HTMLInputElement } | null>(null)
const secretInput = ref<{ $el: HTMLInputElement } | null>(null)
const errorBox = ref<{ $el: HTMLElement } | null>(null)

const busy = computed(() => props.creating || props.status.phase === 'submitting')

const failure = computed(() => {
  if (mismatch.value) return { title: '两次密码不一致', detail: '请重新确认密码。' }
  if (missing.value) {
    return {
      title: missing.value === 'login' ? '请输入账号' : '请输入密码',
      detail: props.initializing ? '请填写管理员账号和密码。' : '账号和密码都需要填写后才能登录。',
    }
  }
  if (props.creationError) return { title: '未能创建管理员', detail: props.creationError }
  return props.status.phase === 'error'
    ? describeLoginError(props.status.reason, props.status.retryAfterSeconds)
    : null
})

const invalidSecret = computed(
  () =>
    missing.value === 'secret' ||
    (props.status.phase === 'error' && props.status.reason === 'credentials'),
)

const notice = computed(() => {
  if (props.reason === 'expired') {
    return '登录已失效，或会话已在别处结束。页面上的管理数据已清除，请重新登录。'
  }
  if (props.reason === 'signed_out') return '已退出登录，服务端已确认清除会话。'
  return null
})

function onSubmit() {
  // 登录中不重复提交：按钮保持可聚焦，这一次激活被忽略。
  if (busy.value) return
  const login = account.value.trim()
  const value = secret.value
  missing.value = !login ? 'login' : !value ? 'secret' : null
  if (missing.value) {
    void nextTick(() => (missing.value === 'login' ? accountInput : secretInput).value?.$el.focus())
    return
  }
  if (props.initializing && confirmation.value !== value) {
    mismatch.value = true
    void nextTick(() => confirmationInput.value?.$el.focus())
    return
  }
  const confirmed = confirmation.value
  confirmation.value = ''
  secret.value = ''
  reveal.value = false
  if (props.initializing) emit('create', login, value, confirmed)
  else emit('submit', login, value)
}

// 错误出现后把焦点放到该处理的地方：凭据错误回到密码框重输，其余错误聚焦错误提示本身。
watch(
  () => props.status,
  (status) => {
    if (status.phase !== 'error') return
    void nextTick(() => {
      if (status.reason === 'credentials') secretInput.value?.$el.focus()
      else errorBox.value?.$el.focus()
    })
  },
)

watch([account, secret, confirmation], () => {
  mismatch.value = false
  if (missing.value) missing.value = null
})

onMounted(() => accountInput.value?.$el.focus())
</script>

<template>
  <AuthLayout>
    <h1 class="text-3xl font-semibold tracking-tight">{{ initializing ? '创建首个管理员' : '登录 API-Manger' }}</h1>
    <p class="mt-2 text-sm text-muted-foreground">{{ initializing ? '创建后自动登录，初始化链接随即失效。' : '使用管理员账号进入管理端。' }}</p>

    <Alert v-if="notice && !failure" variant="warning" class="mt-6">
      <Info class="mt-0.5 size-5 shrink-0 text-warning" aria-hidden="true" />
      <AlertDescription>{{ notice }}</AlertDescription>
    </Alert>

    <!-- 错误提示紧贴表单上方：role=alert 会被朗读，焦点按错误类型落到密码框或此处。 -->
    <Alert
      v-if="failure"
      id="login-error"
      ref="errorBox"
      variant="destructive"
      tabindex="-1"
      class="mt-6"
    >
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ failure.title }}</AlertTitle>
        <AlertDescription>{{ failure.detail }}</AlertDescription>
      </div>
    </Alert>

    <form class="mt-6 space-y-4" method="post" action="#" novalidate @submit.prevent="onSubmit">
      <div class="space-y-1.5">
        <Label for="login-account">账号</Label>
        <Input
          id="login-account"
          ref="accountInput"
          v-model="account"
          name="username"
          type="text"
          autocomplete="username"
          autocapitalize="none"
          autocorrect="off"
          spellcheck="false"
          maxlength="64"
          required
          :aria-invalid="missing === 'login' ? 'true' : undefined"
          :aria-describedby="missing === 'login' ? 'login-error' : initializing ? 'account-help' : undefined"
        />
        <p v-if="initializing" id="account-help" class="text-sm text-muted-foreground">1–64 位，可用小写字母、数字、点、短横线和下划线。</p>
      </div>

      <div class="space-y-1.5">
        <Label for="login-secret">密码</Label>
        <div class="relative">
          <Input
            id="login-secret"
            ref="secretInput"
            v-model="secret"
            name="password"
            :type="reveal ? 'text' : 'password'"
            :autocomplete="initializing ? 'new-password' : 'current-password'"
            autocapitalize="none"
            autocorrect="off"
            spellcheck="false"
            maxlength="1024"
            required
            class="pr-12"
            :aria-invalid="invalidSecret ? 'true' : undefined"
            :aria-describedby="failure ? 'login-error' : initializing ? 'secret-help' : undefined"
          />
          <button
            type="button"
            class="absolute inset-y-0 right-0 grid w-11 place-items-center rounded-md text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring"
            :aria-pressed="reveal"
            :aria-label="reveal ? '隐藏密码' : '显示密码'"
            @click="reveal = !reveal"
          >
            <EyeOff v-if="reveal" class="size-4" aria-hidden="true" />
            <Eye v-else class="size-4" aria-hidden="true" />
          </button>
        </div>
        <p v-if="initializing" id="secret-help" class="text-sm text-muted-foreground">密码长度为 12–1024 字节。</p>
      </div>

      <div v-if="initializing" class="space-y-1.5">
        <Label for="login-confirmation">确认密码</Label>
        <Input id="login-confirmation" ref="confirmationInput" v-model="confirmation"
          type="password" autocomplete="new-password" maxlength="1024" required
          :aria-invalid="mismatch ? 'true' : undefined" :aria-describedby="mismatch ? 'login-error' : undefined" />
      </div>

      <Button
        type="submit"
        class="w-full"
        :aria-disabled="busy ? 'true' : undefined"
        :class="busy ? 'opacity-60' : ''"
      >
        <LoaderCircle v-if="busy" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <LogIn v-else aria-hidden="true" />
        {{ initializing ? (busy ? '创建中' : '创建并登录') : (busy ? '登录中' : '登录') }}
      </Button>
      <p class="sr-only" role="status">{{ busy ? '正在登录' : '' }}</p>
    </form>

    <div class="mt-6 border-t pt-4">
      <Button v-if="initializing" variant="ghost" size="sm" :disabled="busy" @click="emit('cancel')">返回登录</Button>
      <Button v-else variant="ghost" size="sm" @click="emit('health')">查看服务运行状态</Button>
    </div>
  </AuthLayout>
</template>
