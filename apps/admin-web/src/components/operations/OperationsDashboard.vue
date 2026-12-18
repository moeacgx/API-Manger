<script setup lang="ts">
import { computed, ref, shallowRef, watch, onActivated, onDeactivated } from 'vue'
import { RefreshCw } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import { fetchGroupCatalog, fetchSites, fetchModelDirectory } from '@/api/catalog'
import { fetchTrafficTargets, fetchTrafficHistory, type TrafficTarget, type TrafficObservation } from '@/api/traffic'
import { fetchTargets, fetchHome, type FinanceTargetChoice, type FinanceDetail } from '@/api/finance'
import type { AppPage } from '@/lib/app-pages'

const props = defineProps<{ overview?: boolean }>()
const emit = defineEmits<{ navigate: [page: AppPage]; directory: [tab: 'all' | 'groups' | 'models' | 'collected'] }>()
const periods = [1, 7, 30]
const period = ref(1)
const tabs = ['请求流量', '模型用量', '渠道表现', '财务明细']
const tab = ref('请求流量')
const refresh = ref(0)
const active = ref(true)
const busy = ref(false)
const warning = ref('')
const selected = ref('')
const selectedBill = ref('')
const inventory = ref<{ name: string; count: number | null; tab: 'all' | 'groups' | 'models' | 'collected' }[]>([])
const targets = shallowRef<TrafficTarget[]>([])
const history = shallowRef<{ target: TrafficTarget; samples: TrafficObservation[] }[]>([])
const bills = shallowRef<{ choice: FinanceTargetChoice; detail: FinanceDetail }[]>([])
const asOf = ref(Date.now())
onActivated(() => { active.value = true })
onDeactivated(() => { active.value = false })

const since = computed(() => {
  const start = new Date(asOf.value)
  start.setHours(0, 0, 0, 0)
  start.setDate(start.getDate() - period.value + 1)
  return start.getTime() / 1000
})
const within = (window: { start: number; end: number }) => window.start >= since.value && window.end <= asOf.value / 1000 + 1
const formatNumber = (value: number | null) => value === null ? '—' : value.toLocaleString('zh-CN', { maximumFractionDigits: 2 })
const timeText = (stamp: number) => new Date(stamp * 1000).toLocaleString('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })
const share = (a: number, b: number) => b > 0 ? `${(a / b * 100).toFixed(2)}%` : '—'
const amount = (value: string | null, unit: string) => value === null ? '—' : `${unit} ${value}`

watch([active, refresh], async (_, __, cleanup) => {
  if (!active.value) return
  const request = new AbortController()
  const { signal } = request
  cleanup(() => request.abort())
  busy.value = true
  warning.value = ''
  history.value = []
  targets.value = []
  bills.value = []
  inventory.value = []
  const notices = new Set<string>()
  async function catalogCounts() {
    const params = { page: 1, limit: 1 }
    const results = await Promise.allSettled([
      fetchSites(params, { signal }),
      fetchGroupCatalog({ ...params, sort: 'multiplier' }, { signal }),
      fetchModelDirectory(params, { signal }),
      fetchSites({ ...params, collection_state: 'collected' }, { signal }),
    ])
    if (signal.aborted) return
    if (results.some(item => item.status === 'rejected')) notices.add('部分目录统计暂不可用')
    inventory.value = results.map((item, i) => ({
      name: ['全部站点', '分组', '模型', '已收录站点'][i]!,
      count: item.status === 'fulfilled' ? item.value.total : null,
      tab: (['all', 'groups', 'models', 'collected'] as const)[i]!,
    }))
  }
  async function getTraffic() {
    const page = await fetchTrafficTargets({ limit: 20 }, { signal })
    if (signal.aborted) return
    if (page.next) notices.add('展示前 20 个流量目标')
    targets.value = page.items
    if (!page.items.some(t => t.instance.id === selected.value)) selected.value = ''
    // 每次最多同时读取四个已授权目标，避免目录页挤占接口连接。
    const values: typeof history.value = []
    for (let start = 0; start < page.items.length && !signal.aborted; start += 4) {
      const results = await Promise.allSettled(page.items.slice(start, start + 4).map(async target => {
        const data = await fetchTrafficHistory(target.target, { limit: 50 }, { signal })
        if (data.next) notices.add('每个目标展示最近 50 个窗口')
        return { target, samples: data.items }
      }))
      if (signal.aborted) return
      for (const result of results) {
        if (result.status === 'fulfilled') values.push(result.value)
        else notices.add('部分流量读取失败')
      }
      history.value = [...values]
    }
  }
  async function getFinance() {
    const page = await fetchTargets({ limit: 20 }, { signal })
    if (signal.aborted || !page.items.length) return
    if (page.next_cursor) notices.add('展示前 20 个账单目标')
    const data = await fetchHome(page.items.map(t => t.selector), { signal })
    if (signal.aborted) return
    bills.value = page.items.flatMap(choice => {
      const detail = data.items.find(row => row.target === choice.selector)
      return detail?.provenance === 'observed' ? [{ choice, detail }] : []
    })
  }
  const results = await Promise.allSettled([getTraffic(), getFinance(), props.overview ? catalogCounts() : Promise.resolve()])
  if (signal.aborted) return
  results.forEach((result, index) => {
    if (result.status === 'rejected') notices.add(['流量暂不可用', '账单暂不可用', '目录暂不可用'][index]!)
  })
  asOf.value = Date.now()
  warning.value = [...notices].join(' · ')
  busy.value = false
}, { immediate: true })

const instances = computed(() => [...new Map(targets.value.map(t => [t.instance.id, t.instance.label])).entries()])
const windows = computed(() => history.value.flatMap(({ target, samples }) => {
  if (selected.value && target.instance.id !== selected.value) return []
  // 同一目标重复采样或窗口重叠时只采用最近的完整时间段。
  let bound = Infinity
  return [...samples].sort((a,b) => b.window.end - a.window.end || b.received_at - a.received_at).flatMap(sample => {
    if (!sample.metrics || sample.late || sample.metadata.partial || sample.state !== 'Observed' || sample.conflicting || !within(sample.window) || sample.window.end > bound) return []
    bound = sample.window.start
    return [{ target, sample, metrics: sample.metrics }]
  })
}).sort((a,b) => b.sample.window.end - a.sample.window.end))
const totals = computed(() => {
  const rows = windows.value
  const sum = (get: (m: typeof rows[number]['metrics']) => number) => rows.reduce((n,r) => n + get(r.metrics), 0)
  const latencySamples = sum(m => m.avg_latency_ms === null ? 0 : m.latency_samples)
  const tokensKnown = rows.every(r => r.metrics.total_tokens !== undefined && !r.sample.reasons.includes('MissingUsage'))
  return [
    ['渠道请求', formatNumber(rows.length ? sum(m => m.attempts) : null)],
    ['成功率', share(sum(m => m.successes), sum(m => m.attempt_eligible))],
    ['平均延迟', latencySamples ? `${Math.round(sum(m => (m.avg_latency_ms ?? 0) * m.latency_samples) / latencySamples)} ms` : '—'],
    ['Token 用量', formatNumber(rows.length && tokensKnown ? sum(m => m.total_tokens ?? 0) : null)],
  ]
})
const usage = computed(() => {
  const byModel = new Map<string, { model: string; requests: number; input: number; output: number; known: boolean }>()
  for (const { target, metrics, sample } of windows.value) {
    const model = target.requested_model
    const row = byModel.get(model) ?? { model, requests: 0, input: 0, output: 0, known: true }
    row.requests += metrics.attempts
    row.input += metrics.input_tokens ?? 0
    row.output += metrics.output_tokens ?? 0
    row.known &&= metrics.input_tokens !== undefined && metrics.output_tokens !== undefined && !sample.reasons.includes('MissingUsage')
    byModel.set(model, row)
  }
  return [...byModel.values()].sort((a,b) => b.requests - a.requests)
})
const channelRows = computed(() => {
  const latest = new Map<string, typeof windows.value[number]>()
  for (const row of windows.value) {
    if (!latest.has(row.target.target)) latest.set(row.target.target, row)
  }
  return [...latest.values()]
})
const requestTotal = computed(() => usage.value.reduce((sum, m) => sum + m.requests, 0))
const trend = computed(() => {
  const values = new Map<number, number>()
  for (const entry of windows.value) {
    const stamp = new Date(entry.sample.window.start * 1000)
    stamp.setMinutes(0,0,0)
    if (period.value > 1) stamp.setHours(0)
    const bucket = stamp.getTime() / 1000
    values.set(bucket,(values.get(bucket) ?? 0) + entry.metrics.attempts)
  }
  const maximum = Math.max(1,...values.values())
  return [...values.entries()].sort(([a],[b]) => a-b).map(([stamp,n]) => ({ stamp, n, height: 100*n/maximum }))
})
const availableBills = computed(() => bills.value.filter(({detail}) => within(detail.basis.scope.window)
  && (!selected.value || detail.basis.scope.instance_id === selected.value)))
const bill = computed(() => availableBills.value.find(item => item.choice.selector === selectedBill.value) ?? availableBills.value[0])
const financeCards = computed(() => {
  const detail = bill.value?.detail
  const report = detail?.scope_complete && detail.state === 'Complete' && detail.report?.provenance === 'observed' ? detail.report : null
  return [
    ['收入', report ? amount(report.revenue.total, report.currency) : '—'],
    ['成本', report ? amount(report.actual_cost.total, report.currency) : '—'],
    ['毛利', report ? amount(report.gross_profit, report.currency) : '—'],
    ['毛利率', report?.gross_margin != null ? `${(Number(report.gross_margin)*100).toFixed(2)}%` : '—'],
  ]
})
</script>

<template>
  <section aria-label="运营数据" class="min-w-0 space-y-4 tabular-nums">
    <div class="flex flex-wrap items-center gap-2">
      <div role="group" aria-label="时间范围" class="flex rounded-lg bg-muted p-1">
        <Button v-for="days in periods" :key="days" size="sm" variant="ghost" :aria-pressed="period === days"
          class="aria-pressed:bg-card aria-pressed:text-primary aria-pressed:shadow-xs" @click="period = days">{{ days === 1 ? '今日' : `近 ${days} 天` }}</Button>
      </div>
      <select v-if="instances.length" v-model="selected" aria-label="选择实例" class="max-w-full rounded-lg border bg-card px-3 py-2 text-sm">
        <option value="">全部实例</option><option v-for="[id,name] in instances" :key="id" :value="id">{{ name }}</option>
      </select>
      <Button size="sm" variant="outline" class="ml-auto" :disabled="busy" @click="refresh++"><RefreshCw :class="{ 'animate-spin':busy }" />刷新</Button>
    </div>
    <div v-if="!overview" role="group" aria-label="运营报表" class="flex flex-wrap gap-2 border-b pb-2">
      <Button v-for="name in tabs" :key="name" size="sm" variant="ghost" :aria-pressed="tab === name" class="aria-pressed:bg-primary/10 aria-pressed:text-primary" @click="tab = name">{{ name }}</Button>
    </div>
    <p v-if="busy || warning" role="status" class="text-xs text-muted-foreground">{{ busy ? '读取中…' : warning }}</p>
    <template v-if="overview || tab !== '财务明细'">
      <p v-if="windows.length" class="text-xs text-muted-foreground">{{ windows.length }} 个已观测窗口 · 按渠道尝试统计</p>
      <div class="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <div v-for="[label,value] in totals" :key="label" class="min-w-0 rounded-xl border bg-card p-4">
          <p class="text-xs text-muted-foreground">{{ label }}</p><p class="mt-1 break-words text-xl font-semibold tracking-tight sm:text-2xl">{{ value }}</p>
        </div>
      </div>
      <p v-if="!busy && !windows.length" class="text-sm text-muted-foreground">当前范围暂无流量记录</p>
      <div v-if="(overview || tab === '请求流量') && windows.length" class="grid gap-3 md:grid-cols-[1.4fr_1fr]">
        <section class="min-w-0 rounded-xl border bg-card p-4">
          <h2 class="font-semibold">请求趋势</h2>
          <div class="mt-4 flex h-36 items-end gap-1 border-b bg-linear-to-t from-primary/5 to-transparent" aria-label="各时段渠道请求">
            <div v-for="point in trend" :key="point.stamp" class="min-h-px max-w-12 flex-1 rounded-t bg-primary/75 hover:bg-primary"
              :style="{ height: `${point.height}%` }" :title="`${timeText(point.stamp)} · ${point.n} 次`" />
          </div>
          <div v-if="trend.length" class="mt-2 flex justify-between text-xs text-muted-foreground"><span>{{ timeText(trend[0]!.stamp) }}</span><span v-if="trend.length > 1">{{ timeText(trend[trend.length-1]!.stamp) }}</span></div>
        </section>
        <section class="min-w-0 rounded-xl border bg-card p-4">
          <h2 class="font-semibold">模型请求占比</h2>
          <div v-for="model in usage.slice(0,5)" :key="model.model" class="mt-3 space-y-1 text-sm">
            <div class="flex justify-between gap-3"><span class="truncate">{{ model.model }}</span><span>{{ share(model.requests,requestTotal) }}</span></div>
            <div class="h-1.5 rounded-full bg-muted"><div class="h-full rounded-full bg-primary" :style="{ width: `${model.requests*100/(requestTotal || 1)}%` }" /></div>
          </div>
        </section>
      </div>
      <div v-if="!overview && tab === '模型用量' && usage.length" class="overflow-x-auto rounded-xl border bg-card">
        <table class="w-full whitespace-nowrap text-right text-sm"><thead><tr class="bg-muted/50"><th>模型</th><th>请求量</th><th>输入 Token</th><th>输出 Token</th><th>占比</th></tr></thead>
          <tbody><tr v-for="item in usage" :key="item.model"><td>{{ item.model }}</td><td>{{ formatNumber(item.requests) }}</td><td>{{ formatNumber(item.known ? item.input : null) }}</td><td>{{ formatNumber(item.known ? item.output : null) }}</td><td>{{ share(item.requests,requestTotal) }}</td></tr></tbody></table>
      </div>
      <p v-if="!overview && tab === '渠道表现' && windows.length" class="text-xs text-muted-foreground">各渠道最近一个观测窗口</p>
      <div v-if="!overview && tab !== '模型用量' && windows.length" class="overflow-auto rounded-xl border bg-card">
        <table class="w-full whitespace-nowrap text-right text-sm"><thead><tr class="bg-muted/50"><th>实例 / 分组</th><th>模型</th><th>窗口结束</th><th>请求</th><th>失败</th><th>成功率</th><th>平均延迟</th><th>P95 延迟</th></tr></thead>
          <tbody><tr v-for="{target,sample,metrics} in (tab === '渠道表现' ? channelRows : windows)" :key="`${target.target}-${sample.id}`"><td>{{ target.instance.label }} / {{ target.group }}</td><td>{{ target.requested_model }}</td><td>{{ timeText(sample.window.end) }}</td><td>{{ metrics.attempts }}</td><td>{{ metrics.failures }}</td><td>{{ share(metrics.successes,metrics.attempt_eligible) }}</td><td>{{ metrics.avg_latency_ms === null ? '—' : `${formatNumber(metrics.avg_latency_ms)} ms` }}</td><td>{{ metrics.p95_latency_ms === null ? '—' : `${metrics.p95_latency_ms} ms` }}</td></tr></tbody></table>
      </div>
    </template>
    <template v-if="overview || tab === '财务明细'">
      <div class="flex flex-wrap items-center gap-2">
        <h2 class="text-base font-semibold">账单</h2>
        <select v-if="bill" :value="bill.choice.selector" class="max-w-full rounded-md border bg-card px-2 py-1.5 text-sm" aria-label="账单目标" @change="selectedBill = ($event.target as HTMLSelectElement).value">
          <option v-for="entry in availableBills" :key="entry.choice.selector" :value="entry.choice.selector">{{ entry.choice.instance_label }} · {{ entry.choice.group_label }} · {{ entry.choice.requested_model_label }} · {{ timeText(entry.detail.basis.scope.window.end) }}</option>
        </select>
        <span v-if="!busy && (!bill || bill.detail.state !== 'Complete')" class="text-sm text-muted-foreground">{{ bill ? '待结算' : '暂无账单' }}</span>
        <Button variant="ghost" size="sm" class="ml-auto" @click="emit('navigate','finance')">财务核对 ›</Button>
      </div>
      <div class="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <div v-for="[label,value] in financeCards" :key="label" class="min-w-0 rounded-xl border bg-card p-4">
          <p class="text-xs text-muted-foreground">{{ label }}</p><p class="mt-1 break-words text-xl font-semibold text-primary">{{ value }}</p>
        </div>
      </div>
      <div v-if="!overview && bill?.detail.report?.requests.length" class="overflow-x-auto rounded-xl border bg-card">
        <table class="w-full text-right text-sm"><thead><tr><th>模型</th><th>收入</th><th>成本</th><th>毛利</th></tr></thead>
          <tbody><tr v-for="(row,index) in bill.detail.report.requests" :key="index"><td>{{ row.scope.model }}</td><td>{{ amount(row.revenue,bill.detail.report.currency) }}</td><td>{{ amount(row.actual_cost,bill.detail.report.currency) }}</td><td>{{ amount(row.gross_profit,bill.detail.report.currency) }}</td></tr></tbody></table>
      </div>
    </template>
    <div v-if="overview" class="flex flex-wrap justify-between gap-2 rounded-xl border bg-card p-3">
      <Button v-for="item in inventory" :key="item.name" size="sm" variant="ghost" @click="emit('directory', item.tab)">{{ item.name }} <b>{{ formatNumber(item.count) }}</b></Button>
      <Button size="sm" variant="outline" @click="emit('navigate','traffic')">运营明细 ›</Button>
    </div>
  </section>
</template>

<style scoped>
th,td { padding: .75rem; border-bottom: 1px solid var(--border); }
th:first-child,td:first-child { text-align: left; }
</style>
