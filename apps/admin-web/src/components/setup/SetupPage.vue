<script setup lang="ts">
import { computed, ref } from 'vue'
import { Building2, KeyRound, LoaderCircle, RefreshCw, TriangleAlert, Users } from '@lucide/vue'
import type { AccessApi } from '@/api/access'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useAccessSetup } from '@/composables/useAccessSetup'
import { describeAccessError } from '@/lib/access-text'
import CredentialsSection from './CredentialsSection.vue'
import GrantsSection from './GrantsSection.vue'
import InstancesSection from './InstancesSection.vue'
import UsersSection from './UsersSection.vue'

// 设置页只在服务端确认身份后随受保护外壳挂载；入口显示是辅助，
// 直接访问、降权与 403 仍由服务端裁决。api 仅供组件测试注入。
const props = defineProps<{ api?: AccessApi }>()

const setup = useAccessSetup({ api: props.api })
const { phase, snapshot, error, busy, recheck, failure, load, run } = setup

const tab = ref('instances')
// 提交中或待重新读取时锁住所有写入口：一次只发一个命令，409 或结果不确定后必须先重新读取。
const locked = computed(() => busy.value || recheck.value !== null)

const loadError = computed(() => (phase.value === 'error' ? describeAccessError(error.value) : null))
const commandError = computed(() => (failure.value ? describeAccessError(failure.value) : null))

function onTab(value: string | number) {
  if (typeof value === 'string') tab.value = value
}
</script>

<template>
  <section aria-labelledby="setup-title" class="space-y-5">
    <div class="flex flex-wrap items-start justify-between gap-4">
      <div class="min-w-0">
        <h2 id="setup-title" class="text-lg font-semibold">安装设置</h2>
        <p class="mt-1 max-w-2xl text-sm text-muted-foreground">
          依次登记实例、创建独立人员、授予实例权限，再登记目标并授予用途操作权。登记实例与取得业务权限是两个分别审计的动作。
        </p>
      </div>
      <Button variant="outline" :disabled="busy || phase === 'loading'" @click="load()">
        <LoaderCircle v-if="phase === 'loading'" class="animate-spin motion-reduce:animate-none" aria-hidden="true" />
        <RefreshCw v-else aria-hidden="true" />
        重新读取
      </Button>
    </div>

    <Alert v-if="loadError" variant="destructive">
      <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
      <div class="grid gap-1">
        <AlertTitle>{{ loadError.title }}</AlertTitle>
        <AlertDescription>{{ loadError.detail }}</AlertDescription>
      </div>
    </Alert>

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

    <Tabs v-if="snapshot" :model-value="tab" @update:model-value="onTab">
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
