<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue'
import { CircleAlert, CircleCheck, Clock3, KeyRound, RefreshCw } from '@lucide/vue'
import { readAccountSync, refreshAccountSync, resources, type AccountSync, type Resource, type SyncPhase, type TokenSummary } from '@/api/account-sync'
import type { SiteSummary } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { formatTimestamp } from '@/lib/catalog-format'
import SiteGroupBrowser from './SiteGroupBrowser.vue'
import CatalogPagination from './CatalogPagination.vue'

const props = defineProps<{
  siteId: string
  accountId: string
  accountName: string
  site?: SiteSummary
  panel: 'groups' | 'tokens' | 'accounts'
}>()
const emit = defineEmits<{ access: [] }>()
const state = shallowRef<AccountSync | null>(null)
const error = ref('')
const saving = ref(false)
const page = ref(1)
const limit = 10
const titles: Record<Resource, string> = { catalog: '分组与模型', tokens: '令牌' }
const phases: Record<SyncPhase, string> = {
  disconnected: '尚未接入', blocked: '缺少读取许可', idle: '尚未同步', queued: '等待同步',
  running: '同步中', failed: '同步失败', ready: '已同步',
}
const failures = { timeout: '同步超时', rejected: '上游拒绝读取', limited: '上游限流', incomplete: '返回数据不完整', unavailable: '暂时无法读取' }
const statusNames: Record<number, string> = { 1: '启用', 2: '已停用', 3: '已过期', 4: '额度耗尽' }
const visible = computed<readonly Resource[]>(() => props.panel === 'accounts' ? resources : [props.panel === 'tokens' ? 'tokens' : 'catalog'])
const catalog = computed(() => state.value?.resources.catalog)
const tokens = computed(() => state.value?.resources.tokens)
const tokenGroups = computed(() => new Set(state.value?.token_group_keys ?? []))
const previousTokens = computed(() => {
  const catalogTime = catalog.value?.success_at
  const tokenTime = tokens.value?.success_at
  return catalog.value?.phase !== 'ready' || tokens.value?.phase !== 'ready' ||
    !catalogTime || !tokenTime || Date.parse(tokenTime) < Date.parse(catalogTime)
})
const tokenRows = computed(() => tokens.value?.items?.slice((page.value - 1) * limit, page.value * limit) ?? [])
const failed = computed(() => resources.filter(kind => state.value?.resources[kind].phase === 'failed'))
let controller: AbortController | undefined
let timer: ReturnType<typeof setTimeout> | undefined

function tokenScope(item: TokenSummary) {
  if (item.linked_group_keys?.length) return item.linked_group_keys.join('、')
  if (item.group_mode === 'inherit') return '继承账号可用分组'
  if (item.group_mode === 'auto') return `自动组 · ${item.auto_groups?.join('、') || '按账号范围'}`
  if (item.group_ids.length) return `分组 ID ${item.group_ids.join('、')}`
  if (item.auto_groups?.length) return `自动组 · ${item.auto_groups.join('、')}`
  return item.group || '范围待核对'
}

function stop() {
  controller?.abort()
  clearTimeout(timer)
}

async function load(targets?: Resource[]) {
  stop()
  controller = new AbortController()
  const { signal } = controller
  const { siteId, accountId, panel } = props
  saving.value = !!targets
  error.value = ''
  try {
    if (targets && state.value) await refreshAccountSync(state.value, targets, signal)
    if (signal.aborted) return
    const data = await readAccountSync(siteId, accountId, panel === 'tokens', signal)
    if (signal.aborted) return
    if (data.resources.tokens.snapshot_id !== tokens.value?.snapshot_id) page.value = 1
    state.value = data
    if (resources.some(kind => ['queued', 'running'].includes(data.resources[kind].phase)) && data.can_refresh) {
      timer = setTimeout(() => void load(), 2500)
    }
  } catch {
    if (signal.aborted) return
    state.value = null
    error.value = targets ? '提交结果待核对，请重新读取状态。' : '同步状态读取失败。'
  } finally {
    if (!signal.aborted) saving.value = false
  }
}

watch([() => props.siteId, () => props.accountId, () => props.panel], () => {
  state.value = null
  page.value = 1
  void load()
}, { immediate: true, flush: 'sync' })
onBeforeUnmount(stop)
</script>

<template>
  <section class="min-w-0 space-y-3 text-sm tabular-nums [overflow-wrap:anywhere]" :aria-label="`${accountName} 的只读同步`">
    <div v-if="error" role="alert" class="text-destructive">{{ error }} <Button variant="outline" size="sm" @click="load()">重新读取状态</Button></div>
    <p v-else-if="!state" role="status" class="text-muted-foreground">正在读取账号同步状态…</p>
    <template v-else>
      <div class="divide-y rounded-lg border px-3" aria-live="polite">
        <div v-for="kind in visible" :key="kind" class="flex flex-wrap items-center gap-3 py-3">
          <div class="min-w-40 flex-1 space-y-1">
            <p class="flex flex-wrap items-center gap-1.5 font-medium">
              <CircleCheck v-if="state.resources[kind].phase === 'ready'" class="size-4 text-success" />
              <CircleAlert v-else-if="['failed','blocked'].includes(state.resources[kind].phase)" class="size-4 text-warning" />
              <Clock3 v-else class="size-4 text-muted-foreground" />
              {{ accountName }} · {{ titles[kind] }}
              <span :class="{ 'text-warning': state.resources[kind].phase === 'failed' }">{{ phases[state.resources[kind].phase] }}</span>
            </p>
            <p v-if="state.resources[kind].phase === 'failed'" class="text-xs text-warning">
              {{ formatTimestamp(state.resources[kind].attempted_at) }} · {{ failures[state.resources[kind].failure ?? 'unavailable'] }}，当前状态未知。
            </p>
            <p v-if="state.resources[kind].success_at" class="text-xs text-muted-foreground">最近成功 {{ formatTimestamp(state.resources[kind].success_at) }} · New API 只读快照</p>
            <p v-if="!state.can_refresh && state.connection_version" class="text-xs text-muted-foreground">当前服务缺少连接密钥，无法刷新。</p>
          </div>
          <div v-if="panel !== 'accounts'" class="flex gap-3">
            <div v-for="resource in resources" :key="resource" class="border-l pl-3">
              <p class="text-xs text-muted-foreground">{{ titles[resource] }}</p>
              <strong v-if="state.resources[resource].count === null">未知</strong>
              <strong v-else>{{ state.resources[resource].phase === 'ready' ? '' : '上次 ' }}{{ state.resources[resource].count }} {{ resource === 'tokens' ? '条' : '组' }}</strong>
            </div>
          </div>
          <template v-if="['blocked','disconnected'].includes(state.resources[kind].phase)">
            <Button v-if="panel !== 'accounts'" size="sm" variant="outline" @click="emit('access')">查看接入</Button>
          </template>
          <Button v-else-if="state.can_refresh" size="sm" :variant="failed.includes(kind) ? 'default' : 'outline'"
            :disabled="saving || ['queued','running'].includes(state.resources[kind].phase)"
            @click="load(failed.includes(kind) ? failed : [kind])">
            <RefreshCw :class="{ 'animate-spin': state.resources[kind].phase === 'running' }" />
            {{ failed.includes(kind) ? (failed.length === 2 ? '重试两项' : `重试${titles[kind]}`) : `刷新${titles[kind]}` }}
          </Button>
        </div>
      </div>
      <template v-if="panel === 'groups' && site && catalog">
        <SiteGroupBrowser v-if="catalog.count && catalog.revision" :key="catalog.revision + catalog.phase" :site="site" :account-id="accountId"
          :sync-revision="catalog.revision" :token-groups="tokenGroups"
          :previous-tokens="previousTokens" @stale="load()" />
        <p v-else class="text-muted-foreground">{{ catalog.count === null ? '当前账号可用分组未知。' : '最近一次完整读取返回 0 组。' }}</p>
      </template>
      <template v-if="panel === 'tokens' && tokens">
        <ul v-if="tokenRows.length" class="divide-y rounded-lg border">
          <li v-for="item in tokenRows" :key="item.id" class="grid items-center gap-2 p-3 sm:grid-cols-[1fr_1.4fr_1fr]">
            <span class="flex min-w-0 items-center gap-2 font-medium"><KeyRound class="size-4 shrink-0 text-primary" />{{ item.name || `令牌 #${item.id}` }}</span>
            <span>范围　{{ tokenScope(item) }}</span>
            <span class="text-muted-foreground">读取时{{ statusNames[item.status] ?? '状态未知' }}</span>
          </li>
        </ul>
        <p v-else class="text-muted-foreground">{{ tokens.count === null ? '当前令牌数量未知。' : '最近一次完整读取返回 0 条令牌。' }}</p>
        <CatalogPagination v-if="tokens.count && tokens.count > limit" :page="page" :limit="limit" :count="tokenRows.length" :total="tokens.count" @page="page = $event" />
      </template>
    </template>
  </section>
</template>
