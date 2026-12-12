<script setup lang="ts">
import { computed, shallowRef, watch } from 'vue'
import { LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { SessionState } from '@/composables/useSession'
import { describeLogoutUnconfirmed, describeSessionUnavailable } from '@/lib/auth-text'
import AuthLayout from './AuthLayout.vue'

// 身份尚未确认、确认失败或服务端退出未确认时的整页状态。
// 这些状态下都不挂载任何受保护页面，也不显示任何管理数据。
//
// 键盘焦点：重试与重试退出由本页的按钮发起，状态随即同步进入 checking / signing_out。
// 失败块因此在这里保持挂载（等待时沿用上一次的说明），按钮元素不卸载、焦点留在原控件；
// 等待期间用 aria-disabled 与处理函数拒绝重复触发，而不是原生 disabled 把焦点丢到文档。
// 本组件从不在结果返回后调用 focus()：用户自己移开的焦点不会被抢回。
const props = defineProps<{
  state: Extract<
    SessionState,
    { phase: 'checking' | 'unavailable' | 'signing_out' | 'logout_unconfirmed' }
  >
}>()
const emit = defineEmits<{
  retry: []
  'retry-logout': []
  health: []
}>()

type FailurePhase = 'unavailable' | 'logout_unconfirmed'
type SessionAction = 'retry' | 'retry-logout'

const failure = computed(() => {
  if (props.state.phase === 'unavailable') {
    return { phase: 'unavailable' as const, ...describeSessionUnavailable(props.state.reason) }
  }
  if (props.state.phase === 'logout_unconfirmed') {
    return { phase: 'logout_unconfirmed' as const, ...describeLogoutUnconfirmed(props.state.reason) }
  }
  return null
})

// 等待时 props 里已经没有失败原因：沿用进入等待前的说明，避免错误区闪烁。
const retained = shallowRef<{ phase: FailurePhase; title: string; detail: string } | null>(null)
// 本页发起的动作；结果返回（成功由父级接管，失败回到失败态）时清除。
const requested = shallowRef<SessionAction | null>(null)

watch(failure, (value) => {
  if (value) retained.value = value
}, { immediate: true })
watch(
  () => props.state.phase,
  (phase) => {
    if (phase === 'unavailable' || phase === 'logout_unconfirmed') requested.value = null
  },
  { immediate: true },
)

const waiting = computed(() => props.state.phase === 'checking' || props.state.phase === 'signing_out')
// 只有本页发起、且父级确实进入等待时才算处理中：首次自动 checking / 正常 sign_out 都不算。
const busy = computed(() => requested.value !== null && waiting.value)
const shown = computed(() => failure.value ?? (busy.value ? retained.value : null))
const showFailure = computed(() => shown.value !== null)
/** 展示中的失败类型：等待期间沿用上一次，标题、按钮文案与样式都不来回跳。 */
const kind = computed<FailurePhase | null>(() => shown.value?.phase ?? null)
const title = computed(() => (kind.value === 'logout_unconfirmed' ? '退出未确认' : 'API-Manger'))

function act(action: SessionAction) {
  // 等待中重复激活被拒绝：不发第二个请求，也不改变焦点。
  if (busy.value) return
  requested.value = action
  if (action === 'retry') emit('retry')
  else emit('retry-logout')
}
</script>

<template>
  <AuthLayout>
    <h1 class="text-3xl font-semibold tracking-tight">{{ title }}</h1>

    <div
      v-if="waiting"
      role="status"
      class="mt-6 flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      {{ state.phase === 'signing_out' ? '正在退出，等待服务端确认…' : '正在确认登录状态…' }}
    </div>

    <!-- 独立于等待状态渲染：由本页发起的重试在等待期间保留同一批元素与焦点。 -->
    <template v-if="showFailure">
      <Alert variant="destructive" class="mt-6">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ shown?.title }}</AlertTitle>
          <AlertDescription>{{ shown?.detail }}</AlertDescription>
        </div>
      </Alert>
      <div class="mt-4 flex flex-wrap gap-2">
        <Button
          v-if="kind === 'logout_unconfirmed'"
          :aria-disabled="busy ? 'true' : undefined"
          class="aria-disabled:opacity-60"
          @click="act('retry-logout')"
        >
          <RefreshCw aria-hidden="true" />
          重试退出
        </Button>
        <Button
          :variant="kind === 'logout_unconfirmed' ? 'outline' : 'default'"
          :aria-disabled="busy ? 'true' : undefined"
          class="aria-disabled:opacity-60"
          @click="act('retry')"
        >
          <RefreshCw v-if="kind !== 'logout_unconfirmed'" aria-hidden="true" />
          {{ kind === 'logout_unconfirmed' ? '重新检查登录状态' : '重试' }}
        </Button>
      </div>
      <!-- 另查健康状态维持原边界：等待期间不提供入口。 -->
      <div v-if="!busy" class="mt-6 border-t pt-4">
        <Button variant="ghost" size="sm" @click="emit('health')">查看服务运行状态</Button>
      </div>
    </template>
  </AuthLayout>
</template>
