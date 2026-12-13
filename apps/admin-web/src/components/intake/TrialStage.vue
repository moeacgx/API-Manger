<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { RefreshCw, Play, Ban } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { previewRule, startTrial, stopTrial, trials, type IntakeRule, type IntakeTrial, type PreviewItem } from '@/api/intake'
import { reasonLabel } from '@/lib/intake-format'
import { formatTimestamp } from '@/lib/catalog-format'

defineProps<{ rules: IntakeRule[] }>()
const rule = ref('')
const version = ref(0)
const candidates = ref<PreviewItem[]>([])
const line = ref('')
const plan = ref('')
const revision = ref('')
const seconds = ref('')
const busy = ref(false)
const message = ref('')
const items = ref<IntakeTrial[]>([])
const page = ref(1)
const total = ref(0)
const labels: Record<string,string> = { stopped:'已停止待审流转', queued:'等待质量执行器', running:'试测中',
  failed:'试测未通过', blocked:'执行受阻', observing:'观察中', pending_review:'待人工审核',
  facts_changed:'授权、归属、报价或规则已变化', evidence_invalid:'质量证据不足或许可失效',
  superseded:'已有更新试测', unknown:'结果未知', expired:'已过期', cancelled:'已取消', budget_exhausted:'预算不足',
  target_not_registered:'未登记正式质量目标', trial_not_authorized:'未取得正式试测许可或模型不符',
  intake_scope_changed:'规则、账号或厂商归属已变更', not_configured:'未配置执行器',
  prior_unresolved:'该线路已有未结试测', plan_scope_changed:'需启用的单线路非周期方案，至少两轮，且版本和分组一致' }
async function run(action: () => Promise<void>) {
  if (busy.value) return
  busy.value = true
  message.value = ''
  try { await action() } catch { message.value = '操作未确认，请刷新中转区并核对账号许可、本组厂商证据与方案版本。' }
  finally { busy.value = false }
}
async function refresh() {
  items.value = []
  items.value = (await trials()).items
}
function select(next: number) {
  line.value = ''
  candidates.value = []
  total.value = 0
  if (!rule.value) return
  void run(async () => {
    const data = await previewRule(rule.value,{page:next,limit:25})
    version.value = data.rule_version
    candidates.value = data.items
    page.value = next
    total.value = data.total
  })
}
function submit() {
  const quote = candidates.value.find(i => i.candidate.line_id === line.value && i.eligible && i.account_id)?.candidate.quote_id
  if (!quote || !plan.value.trim() || !/^\d+$/.test(seconds.value) || Number(seconds.value)>604800 || !/^[1-9]\d*$/.test(revision.value)) {
    message.value = '请选择有核验报价的账号线路，填写正式方案键、正整数版本与 0 至 604800 秒观察期。'
    return
  }
  void run(async () => {
    const result = await startTrial({rule_id:rule.value,rule_version:version.value,line_id:line.value,quote_id:quote,
      plan_key:plan.value.trim(),plan_version:Number(revision.value),observation_seconds:Number(seconds.value)})
    message.value = result.blocked ? (Array.isArray(result.blocked) ? result.blocked.map(reasonLabel).join('、') : labels[result.blocked] ?? result.blocked)
      : result.reused ? '已保留原试测与观察期。' : '已登记，请核对质量任务状态。'
    await refresh()
  })
}
onMounted(() => void run(refresh))
</script>
<template>
  <section class="mb-5 space-y-3 border-b pb-4 text-sm" aria-label="正式试测中转区" :aria-busy="busy">
    <div class="flex flex-wrap items-center justify-between"><h3 class="font-semibold">正式试测中转区 · 最近 25 条</h3>
      <Button variant="ghost" size="sm" :disabled="busy" @click="run(refresh)"><RefreshCw aria-hidden="true" />刷新并复核</Button></div>
    <details><summary class="cursor-pointer py-2">从已启用规则选择模型</summary>
      <form class="grid gap-3 sm:grid-cols-2" @submit.prevent="submit">
        <label>规则与目标<select v-model="rule" :disabled="busy" class="block h-10 w-full rounded-md border bg-background" @change="select(1)"><option value="">请选择</option>
          <option v-for="r in rules.filter(r => r.enabled)" :key="r.id" :value="r.id">{{ r.name }} · {{ r.target.instance_id }}/{{ r.target.group_id }}</option></select></label>
        <label>账号 / 原组 / 模型<select v-model="line" :disabled="busy" class="block h-10 w-full rounded-md border bg-background"><option value="">请选择</option>
          <option v-for="i in candidates" :key="i.candidate.line_id" :value="i.candidate.line_id" :disabled="!i.eligible || !i.account_id">{{ i.account_id ?? '归属未知' }} / {{ i.upstream_key }} / {{ i.candidate.model_key }} {{ i.reasons.map(reasonLabel).join('、') }}</option></select></label>
        <div v-if="total>25" class="sm:col-span-2"><Button type="button" variant="ghost" :disabled="busy || page<=1" @click="select(page-1)">上一页</Button>{{ page }}<Button type="button" variant="ghost" :disabled="busy || page*25>=total" @click="select(page+1)">下一页</Button></div>
        <label>正式质量方案键<Input v-model="plan" /></label><label>方案版本<Input v-model="revision" inputmode="numeric" /></label>
        <label>通过后观察秒数<Input v-model="seconds" inputmode="numeric" /></label>
        <Button type="submit" class="self-end" :disabled="busy || !line"><Play aria-hidden="true" />提交所选模型正式试测</Button>
      </form>
    </details>
    <p role="status">{{ busy ? '正在核对…' : message }}</p>
    <p v-if="!busy && !items.length && !message" class="text-muted-foreground">暂无正式试测记录</p>
    <div v-for="item in items" :key="item.job_id" class="flex flex-wrap items-center justify-between gap-2 border-t py-2">
      <div class="min-w-0 break-all"><strong>{{ item.model }} · {{ labels[item.state] ?? item.state }}</strong>
        <p>{{ item.account }} / {{ item.group }} · {{ item.plan }} · {{ labels[item.reason] ?? item.reason }}</p>
        <p>观察 {{ item.seconds }} 秒 · {{ item.start ? formatTimestamp(item.start) : '尚未开始' }} 至 {{ item.end ? formatTimestamp(item.end) : '未定' }}</p></div>
      <Button v-if="item.state !== 'stopped'" variant="outline" size="sm" :disabled="busy" @click="run(async () => { await stopTrial(item.job_id); await refresh() })"><Ban aria-hidden="true" />停止待审流转</Button>
    </div>
  </section>
</template>
