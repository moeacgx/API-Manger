<script setup lang="ts">
import { ref, watch } from 'vue'
import LoginPage from '@/components/auth/LoginPage.vue'
import PublicHealthPage from '@/components/auth/PublicHealthPage.vue'
import SessionStatusPage from '@/components/auth/SessionStatusPage.vue'
import ChannelCatalog from '@/components/catalog/ChannelCatalog.vue'
import FinanceOverviewPage from '@/components/finance/FinanceOverviewPage.vue'
import IntakePage from '@/components/intake/IntakePage.vue'
import OperationsAssistantPage from '@/components/ops-assistant/OperationsAssistantPage.vue'
import OperationsHomePage from '@/components/operations/OperationsHomePage.vue'
import QualityPage from '@/components/quality/QualityPage.vue'
import SetupPage from '@/components/setup/SetupPage.vue'
import AppShell from '@/components/shell/AppShell.vue'
import ReadinessPanel from '@/components/shell/ReadinessPanel.vue'
import TrafficHistoryPage from '@/components/traffic/TrafficHistoryPage.vue'
import { useReadiness } from '@/composables/useReadiness'
import { useSession } from '@/composables/useSession'
import { DEFAULT_PAGE, resolveLandingPage, type AppPage } from '@/lib/app-pages'

const page = ref<AppPage>(DEFAULT_PAGE)
// 登录前可见的健康页；只显示后端就绪状态，不含管理数据。
const publicHealth = ref(false)
const { state, check } = useReadiness()
const { state: session, loginStatus, refresh, signIn, signOut } = useSession()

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
  },
)

// 会话失效（401）后保留“上次所在页”，重新登录后只回到已登记的内部页面；
// 主动退出则回到默认页。页面目标只来自这里的内存状态，不读取 URL。
watch(
  () => session.value.phase,
  (phase) => {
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
</script>

<template>
  <!-- 受保护页面只在身份已由服务端确认时挂载；:key 绑定会话代际，新会话一定重新取数据。 -->
  <AppShell
    v-if="session.phase === 'authenticated'"
    :key="session.epoch"
    :page="page"
    :user="session.user"
    @navigate="page = $event"
    @logout="signOut"
  >
    <!-- 保留目录页的筛选条件，切换页面后返回仍停在原来的视图。 -->
    <KeepAlive>
      <ReadinessPanel v-if="page === 'readiness'" :view="state" @retry="check" />
      <ChannelCatalog v-else-if="page === 'catalog'" :role="session.user.role" />
      <SetupPage v-else-if="page === 'setup'" />
      <IntakePage
        v-else-if="page === 'intake'"
        :role="session.user.role"
        :focus-job-id="intakeFocus?.jobId ?? null"
        :focus-nonce="intakeFocus?.nonce ?? 0"
      />
      <QualityPage v-else-if="page === 'quality'" />
      <OperationsHomePage
        v-else-if="page === 'operations'"
        :role="session.user.role"
        @navigate="page = resolveLandingPage($event, session.user.role)"
        @open-job="openIntakeJob"
      />
      <OperationsAssistantPage v-else-if="page === 'ops-assistant'" />
      <FinanceOverviewPage v-else-if="page === 'finance'" />
      <TrafficHistoryPage v-else-if="page === 'traffic'" />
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
