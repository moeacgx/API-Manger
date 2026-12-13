<script setup lang="ts">
import { computed, ref } from 'vue'
import { Building2, KeyRound, LoaderCircle, RefreshCw, TriangleAlert, Users } from '@lucide/vue'
import type { AccessApi } from '@/api/access'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { HelpTip } from '@/components/ui/help'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useAccessSetup } from '@/composables/useAccessSetup'
import { describeAccessError } from '@/lib/access-text'
import CredentialsSection from './CredentialsSection.vue'
import GrantsSection from './GrantsSection.vue'
import InstancesSection from './InstancesSection.vue'
import UsersSection from './UsersSection.vue'
import AssistantModelConnection from '../ops-assistant/AssistantModelConnection.vue'
import PlanDefaultsSection from './PlanDefaultsSection.vue'

// 设置页只在服务端确认身份后随受保护外壳挂载；入口显示是辅助，
// 直接访问、降权与 403 仍由服务端裁决。api 仅供组件测试注入。
const props = defineProps<{ api?: AccessApi; ownerId?: number; role?: string }>()

const setup = useAccessSetup({ api: props.api })
const { phase, snapshot, stale, error, busy, recheck, failure, receipt, load, run, clearReceipt } = setup

const tab = ref('instances')
// 只有成功读取达到 ready 才启用写入口：加载中或读取失败时旧快照只读供核对，
// 据它提交可能重复创建同名实例。409 或结果不确定后同样必须先重新读取。
const locked = computed(() => busy.value || recheck.value !== null || phase.value !== 'ready')

const loadError = computed(() => (phase.value === 'error' ? describeAccessError(error.value) : null))
const commandError = computed(() => (failure.value ? describeAccessError(failure.value) : null))

function onTab(value: string | number) {
  if (typeof value !== 'string' || value === tab.value) return
  // 切页不保留上一次的写入回执：它只描述离开前的那一次操作。
  clearReceipt()
  tab.value = value
}
</script>

<template>
  <section aria-labelledby="setup-title" class="space-y-5">
    <section v-if="role === 'administrator'" class="space-y-4" aria-label="全局参数">
      <h2 class="text-lg font-semibold">全局参数</h2>
      <PlanDefaultsSection />
      <AssistantModelConnection :role="role" />
      <p class="text-sm text-muted-foreground">上游账号与接入许可请到「渠道管理 → 已收录站点 → 账号 / 接入」核对。</p>
    </section>
    <div class="flex flex-wrap items-start justify-between gap-4">
      <div class="flex min-w-0 flex-wrap items-center gap-2">
        <h2 id="setup-title" class="text-lg font-semibold">{{ ownerId ? '账号安全' : '安装设置' }}</h2>
        <HelpTip v-if="!ownerId" label="安装顺序与审计口径">
          依次登记实例、创建独立人员、授予实例权限，再登记目标并授予用途操作权。登记实例与取得业务权限是两个分别审计的动作。
        </HelpTip>
      </div>
      <Button variant="outline" :disabled="busy || phase === 'loading'" @click="load()">
        <LoaderCircle v-if="phase === 'loading'" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <RefreshCw v-else aria-hidden="true" />
        重新读取
      </Button>
    </div>

    <Alert v-if="loadError" variant="destructive" :id="stale ? 'setup-stale-notice' : undefined">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ loadError.title }}</AlertTitle>
        <AlertDescription>{{ loadError.detail }}</AlertDescription>
        <!-- 旧快照只读：不是最新数据，写入口已停用。 -->
        <p v-if="stale" class="text-sm">
          下面是上一次读取的快照，不是最新；只能用于核对，写入口已停用。请重新读取后再操作。
        </p>
      </div>
    </Alert>

    <!-- 已确认的写入回执：刷新失败时继续显示，恢复只有重新读取，不重发命令。 -->
    <section v-if="receipt" aria-labelledby="setup-receipt-title" class="rounded-lg border border-success/40 bg-success-soft p-4">
      <h3 id="setup-receipt-title" class="text-sm font-semibold">已写入</h3>
      <p class="mt-1 break-all text-sm">
        操作号 {{ receipt.operation_id }} · {{ receipt.object_kind }} · ID {{ receipt.object_id }} · 版本 {{ receipt.version
        }}<span v-if="receipt.stable_key"> · 稳定键 {{ receipt.stable_key }}</span><span v-if="receipt.target_id !== null"> · 目标 ID {{ receipt.target_id }}</span>
      </p>
      <p v-if="stale" class="mt-1 text-sm">
        列表暂未更新：服务端已确认这次写入，但列表读取失败。请重新读取核对；页面不会重发这条命令。
      </p>
      <p v-else-if="phase === 'loading'" class="mt-1 text-sm" role="status">正在更新列表…</p>
      <div v-if="stale" class="mt-2">
        <Button size="sm" variant="outline" @click="load()">重新读取当前状态</Button>
      </div>
    </section>

    <!-- 命令失败：409 与结果不确定时必须由人重新读取后才能再提交，页面不会自动重试。 -->
    <Alert v-if="commandError" id="setup-command-error" variant="destructive" tabindex="-1">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ commandError.title }}</AlertTitle>
        <AlertDescription>{{ commandError.detail }}</AlertDescription>
        <div v-if="recheck !== null">
          <Button size="sm" variant="outline" class="mt-2" @click="load()">重新读取当前状态</Button>
        </div>
      </div>
    </Alert>

    <UsersSection v-if="snapshot && ownerId" :snapshot="snapshot" :owner-id="ownerId" :locked="locked" :run="run" />
    <Tabs v-else-if="snapshot" :model-value="tab" @update:model-value="onTab">
      <TabsList aria-label="设置分区">
        <TabsTrigger value="instances">
          <Building2 aria-hidden="true" />
          实例与目标
        </TabsTrigger>
        <TabsTrigger value="people">
          <Users aria-hidden="true" />
          人员与授权
        </TabsTrigger>
        <TabsTrigger value="credentials">
          <KeyRound aria-hidden="true" />
          凭据
        </TabsTrigger>
      </TabsList>

      <TabsContent value="instances" class="mt-4 space-y-4">
        <InstancesSection :snapshot="snapshot" :locked="locked" :run="run" />
      </TabsContent>
      <TabsContent value="people" class="mt-4 space-y-4">
        <UsersSection :snapshot="snapshot" :locked="locked" :run="run" />
        <GrantsSection :snapshot="snapshot" :locked="locked" :run="run" />
      </TabsContent>
      <TabsContent value="credentials" class="mt-4 space-y-4">
        <CredentialsSection :snapshot="snapshot" :api="props.api" />
      </TabsContent>
    </Tabs>
  </section>
</template>
