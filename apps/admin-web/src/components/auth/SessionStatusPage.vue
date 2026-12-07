<script setup lang="ts">
import { computed } from 'vue'
import { LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import type { SessionState } from '@/composables/useSession'
import { describeLogoutUnconfirmed, describeSessionUnavailable } from '@/lib/auth-text'
import AuthLayout from './AuthLayout.vue'

// 身份尚未确认、确认失败或服务端退出未确认时的整页状态。
// 这些状态下都不挂载任何受保护页面，也不显示任何管理数据。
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

const failure = computed(() => {
  if (props.state.phase === 'unavailable') return describeSessionUnavailable(props.state.reason)
  if (props.state.phase === 'logout_unconfirmed') return describeLogoutUnconfirmed(props.state.reason)
  return null
})
const waiting = computed(() => props.state.phase === 'checking' || props.state.phase === 'signing_out')
</script>

<template>
  <AuthLayout>
    <h1 class="text-3xl font-semibold tracking-tight">
      {{ state.phase === 'logout_unconfirmed' ? '退出未确认' : 'API-Manger' }}
    </h1>

    <div
      v-if="waiting"
      role="status"
      class="mt-6 flex items-center gap-2 text-sm text-muted-foreground"
    >
      <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
      {{ state.phase === 'signing_out' ? '正在退出，等待服务端确认…' : '正在确认登录状态…' }}
    </div>

    <template v-else-if="failure">
      <Alert variant="destructive" class="mt-6">
        <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
        <div class="grid gap-1">
          <AlertTitle>{{ failure.title }}</AlertTitle>
          <AlertDescription>{{ failure.detail }}</AlertDescription>
        </div>
      </Alert>
      <div class="mt-4 flex flex-wrap gap-2">
        <Button v-if="state.phase === 'logout_unconfirmed'" @click="emit('retry-logout')">
          <RefreshCw aria-hidden="true" />
          重试退出
        </Button>
        <Button
          :variant="state.phase === 'logout_unconfirmed' ? 'outline' : 'default'"
          @click="emit('retry')"
        >
          <RefreshCw v-if="state.phase !== 'logout_unconfirmed'" aria-hidden="true" />
          {{ state.phase === 'logout_unconfirmed' ? '重新检查登录状态' : '重试' }}
        </Button>
      </div>
      <div class="mt-6 border-t pt-4">
        <Button variant="ghost" size="sm" @click="emit('health')">查看服务运行状态</Button>
      </div>
    </template>
  </AuthLayout>
</template>
