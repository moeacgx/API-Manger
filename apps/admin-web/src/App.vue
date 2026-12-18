<script setup lang="ts">
import { computed, provide, ref, watch } from 'vue'
import { personalKey } from '@/composables/usePersonal'
import LoginPage from '@/components/auth/LoginPage.vue'
import AuthLayout from '@/components/auth/AuthLayout.vue'
import { Button } from '@/components/ui/button'
import { useSetupLink } from '@/composables/useSetupLink'
import PublicHealthPage from '@/components/auth/PublicHealthPage.vue'
import SessionStatusPage from '@/components/auth/SessionStatusPage.vue'
import ChannelCatalog from '@/components/catalog/ChannelCatalog.vue'
import FinanceOverviewPage from '@/components/finance/FinanceOverviewPage.vue'
import IntakePage from '@/components/intake/IntakePage.vue'
import OperationsAssistantWorkspace from '@/components/ops-assistant/OperationsAssistantWorkspace.vue'
import OperationsDashboard from '@/components/operations/OperationsDashboard.vue'
import OperationsHomePage from '@/components/operations/OperationsHomePage.vue'
import QualityPage from '@/components/quality/QualityPage.vue'
import type { LineItem } from '@/api/catalog'
import SetupPage from '@/components/setup/SetupPage.vue'
import AppShell from '@/components/shell/AppShell.vue'
import ReadinessPanel from '@/components/shell/ReadinessPanel.vue'
import TrafficHistoryPage from '@/components/traffic/TrafficHistoryPage.vue'
import { useReadiness } from '@/composables/useReadiness'
import { useSession } from '@/composables/useSession'
import { isValidSiteId } from '@/api/quality'
import { DEFAULT_PAGE, resolveLandingPage, type AppPage, type ChannelIntent } from '@/lib/app-pages'

const page = ref<AppPage>(DEFAULT_PAGE)
const qualityTarget = ref<LineItem | null>(null)
const qualityModelKey = ref<string | null>(null)
let qualityTargetNonce = 0
function openQualityTarget(payload: { target?: LineItem; modelKey?: string }) {
  qualityTargetNonce++
  qualityTarget.value = payload.target ?? null
  qualityModelKey.value = payload.target?.model_key ?? payload.modelKey ?? null
  page.value = 'quality'
}
watch(page, next => {
  if (next !== 'quality') {
    qualityTarget.value = null
    qualityModelKey.value = null
  }
})
// 登录前可见的健康页；只显示后端就绪状态，不含管理数据。
const publicHealth = ref(false)
// 运行状态是可选排障项：启动时不预取，只在账户菜单或登录页打开时才检查。
const { state, check } = useReadiness({ autoStart: false })
const { state: session, loginStatus, refresh, signIn, signOut } = useSession({ autoStart: false })
const personal = computed(() => session.value.phase === 'authenticated' ? session.value.user.personal : undefined)
provide(personalKey, personal)
const { active, checking, blocked, error, busy, create, finish } = useSetupLink(refresh)
if (!active.value) void refresh()

// 模型详情是目录页自己的层级：它把模型名作为页面 H1（与 Demo 一致），
// 此时外壳不再重复渲染通用页名，避免一屏出现两个页面标题、也避免顶栏区多出一行标题。
// 详情状态只由目录组件上报，切换页面或离开目录时立即复位，不跨页残留。
const catalogDetailOpen = ref(false)
function setCatalogDetail(open: boolean) {
  catalogDetailOpen.value = open
}
watch(page, () => {
  catalogDetailOpen.value = false
})

// 运营首页待办精确直达：点击某条待办时带上 job_id 与自增 nonce，
// 让 IntakePage 切到试测队列并展开该任务；同一条重复点击也会重新触发。
const intakeFocus = ref<{ jobId: string; nonce: number } | null>(null)
let intakeNonce = 0
function openIntakeJob(jobId: string) {
  intakeNonce += 1
  intakeFocus.value = { jobId, nonce: intakeNonce }
  page.value = 'intake'
}
// 会话代际变化（重新登录/退出/401）时作废旧的直达目标，不把旧任务带进新会话。
watch(
  () => (session.value.phase === 'authenticated' ? session.value.epoch : null),
  () => {
    intakeFocus.value = null
    channelIntent.value = null
    siteDirectoryRequest.value = 0
    qualityTarget.value = null
    qualityModelKey.value = null
  },
)

// 模型测试证据卡片 → 渠道管理的一次性直达：只带精确站点 ID 与意图，不带站点名。
// 带自增 nonce，同一目标重复点击会重新触发；离开渠道管理、会话换代或角色变化即作废，
// 不会把迟到或旧的意图带进别的页面、别的会话。
const channelIntent = ref<ChannelIntent | null>(null)
const siteDirectoryRequest = ref(0)
const directoryTarget = ref<'all' | 'groups' | 'models' | 'collected'>('all')
function browseSites(target: 'all' | 'groups' | 'models' | 'collected' = 'all') {
  directoryTarget.value = target
  siteDirectoryRequest.value++
  navigate('catalog')
}
let channelNonce = 0
function openChannel(payload: { siteId: string; intent: 'groups' | 'edit' }) {
  if (session.value.phase !== 'authenticated') return
  if (!payload || !isValidSiteId(payload.siteId)) return
  if (payload.intent !== 'groups' && payload.intent !== 'edit') return
  channelNonce += 1
  channelIntent.value = { siteId: payload.siteId, intent: payload.intent, nonce: channelNonce }
  page.value = 'channels'
}
watch(page, (next) => {
  if (next !== 'channels') channelIntent.value = null
})
watch(
  () => (session.value.phase === 'authenticated' ? session.value.user.role : null),
  () => {
    channelIntent.value = null
  },
)

// 会话失效（401）后保留“上次所在页”，重新登录后只回到已登记的内部页面；
// 主动退出则回到默认页。页面目标只来自这里的内存状态，不读取 URL。
watch(
  () => session.value.phase,
  (phase) => {
    if (phase !== 'authenticated') siteDirectoryRequest.value = 0
    if (phase === 'authenticated') {
      publicHealth.value = false
      const current = session.value
      page.value = resolveLandingPage(
        page.value,
        current.phase === 'authenticated' ? current.user.role : undefined,
      )
    }
  },
)
watch(
  () => (session.value.phase === 'anonymous' ? session.value.reason : null),
  (reason) => {
    if (reason === 'signed_out') page.value = DEFAULT_PAGE
  },
)

function openHealth() {
  publicHealth.value = true
  void check()
}

// 打开排障页时才读取一次后端状态；重复进入不叠加请求。
function openReadiness() {
  page.value = 'readiness'
  void check()
}

function navigate(target: AppPage) {
  if (target === 'readiness') {
    openReadiness()
    return
  }
  // 页内链接同样只落到已登记的内部页面；降权目标由 resolveLandingPage 换回默认页。
  page.value = resolveLandingPage(
    target,
    session.value.phase === 'authenticated' ? session.value.user.role : undefined,
  )
}
</script>

<template>
  <AuthLayout v-if="active && (checking || blocked)">
    <h1 class="text-3xl font-semibold tracking-tight">初始化 API-Manger</h1>
    <p v-if="checking" class="mt-2 text-sm text-muted-foreground" role="status">正在验证初始化链接…</p>
    <template v-else>
      <p class="mt-4 text-sm" role="alert">{{ blocked }}</p>
      <Button class="mt-6 w-full" @click="finish">返回登录</Button>
    </template>
  </AuthLayout>
  <LoginPage v-else-if="active" initializing reason="initial" :status="loginStatus"
    :creating="busy" :creation-error="error" @create="create" @cancel="finish" />
  <!-- 受保护页面只在身份已由服务端确认时挂载；:key 绑定会话代际，新会话一定重新取数据。 -->
  <AppShell
    v-else-if="session.phase === 'authenticated'"
    :key="session.epoch"
    :page="page"
    :user="session.user"
    :hide-title="((page === 'catalog' || page === 'channels') && catalogDetailOpen) || page === 'ops-assistant'"
    @navigate="navigate"
    @logout="signOut"
  >
    <!-- 保留各页筛选与视图条件，切换页面后返回仍停在原来的状态。
         渠道与分组和渠道管理共用目录组件，但各自的 key 不同，KeepAlive 缓存互不串用。 -->
    <KeepAlive>
      <ReadinessPanel v-if="page === 'readiness'" :view="state" @retry="check" />
      <ChannelCatalog
        v-else-if="page === 'catalog'"
        key="catalog"
        :role="session.user.role"
        :site-directory-request="siteDirectoryRequest"
        :directory-target="directoryTarget"
        @open-quality="openQualityTarget"
        @detail-change="setCatalogDetail"
      />
      <ChannelCatalog
        v-else-if="page === 'channels'"
        key="channels"
        management
        :role="session.user.role"
        :channel-intent="channelIntent"
        @browse-sites="browseSites"
        @open-quality="openQualityTarget"
        heading="站点与账号维护"
        description="至少一个可见账号已保存登录信息的站点归入已收录。收藏、同步状态与上架不影响收录。"
        @detail-change="setCatalogDetail"
      />
      <SetupPage v-else-if="page === 'setup'" :role="session.user.role" :owner-id="personal ? session.user.id : undefined" />
      <IntakePage
        v-else-if="page === 'intake'"
        :role="session.user.role"
        :focus-job-id="intakeFocus?.jobId ?? null"
        :focus-nonce="intakeFocus?.nonce ?? 0"
      />
      <QualityPage
        v-else-if="page === 'quality'"
        :user-id="session.user.id"
        :role="session.user.role"
        :key="`quality-${qualityTargetNonce}`"
        :initial-target="qualityTarget"
        :initial-model-key="qualityModelKey"
        @open-channel="openChannel"
      />
      <OperationsHomePage
        v-else-if="page === 'operations'"
        :role="session.user.role"
        @navigate="navigate"
        @open-job="openIntakeJob"
        @directory="browseSites"
      />
      <OperationsAssistantWorkspace v-else-if="page === 'ops-assistant'" :role="session.user.role" />
      <FinanceOverviewPage v-else-if="page === 'finance'" />
      <OperationsDashboard v-else-if="page === 'traffic'" @navigate="navigate" />
      <TrafficHistoryPage v-else-if="page === 'traffic-history'" />
      <QualityPage v-else />
    </KeepAlive>
  </AppShell>

  <PublicHealthPage
    v-else-if="publicHealth && session.phase !== 'signing_out'"
    :view="state"
    @retry="check"
    @back="publicHealth = false"
  />

  <LoginPage
    v-else-if="session.phase === 'anonymous'"
    :status="loginStatus"
    :reason="session.reason"
    @submit="signIn"
    @health="openHealth"
  />

  <SessionStatusPage
    v-else
    :state="session"
    @retry="refresh"
    @retry-logout="signOut"
    @health="openHealth"
  />
</template>
