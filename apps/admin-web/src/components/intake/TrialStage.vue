<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { RefreshCw, Play, Ban } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import DispatchCheckDialog from './DispatchCheckDialog.vue'
import { Dialog, DialogContent, DialogTitle, DialogDescription } from '@/components/ui/dialog'
import { Check, X } from '@lucide/vue'
import { decideTrial, IntakeApiError } from '@/api/intake'
import { previewRule, batchTrials, stopTrial, trials, type IntakeRule, type IntakeTrial, type PreviewItem } from '@/api/intake'
import { reasonLabel } from '@/lib/intake-format'
import { formatTimestamp } from '@/lib/catalog-format'

const props = defineProps<{ rules: IntakeRule[] }>()
const rule = ref('')
const version = ref(0)
const candidates = ref<PreviewItem[]>([])
const group = ref('')
const selected = ref<string[]>([])
const drafts = ref<Record<string,{plan:string;revision:string}>>({})
const groups = computed(() => [...new Map(candidates.value.filter(i => i.account_id).map(i => [i.candidate.group_id,i] as const)).values()])
const current = computed(() => groups.value.find(i => i.candidate.group_id === group.value))
const members = computed(() => candidates.value.filter(i => i.account_id === current.value?.account_id && i.candidate.group_id === group.value))
const receipts = ref<string[]>([])
const stage = ref('')
const review = ref<IntakeTrial | null>(null)
const note = ref('')
const failure = ref('')
async function decide(choice: 'approve' | 'reject') {
  const item = review.value
  if (!item || busy.value) return
  if (choice === 'reject' && !note.value.trim()) { failure.value = '请填写驳回原因。'; return }
  if (new TextEncoder().encode(note.value.trim()).length > 1000) { failure.value = '原因不能超过 1000 字节。'; return }
  busy.value = true
  failure.value = ''
  try {
    await decideTrial(item,choice,note.value.trim())
    review.value = null
    message.value = choice === 'approve' ? '已批准待下发，尚未下发。' : '已驳回。'
    await refresh()
  } catch (e) {
    if (!review.value) message.value += ' 清单刷新失败，请重新读取。'
    else failure.value = e instanceof IntakeApiError && e.kind === 'conflict'
      ? '记录已变化、失效或已有其他决定，请关闭后刷新清单。' : '决定未确认，请刷新核对记录及审核权限。'
  } finally { busy.value = false }
}
const historyPage = ref(1)
const historyTotal = ref(0)
let epoch = 0
function clearSelection() {
  epoch++
  selected.value = []
  receipts.value = []
  drafts.value = Object.fromEntries(members.value.map(i => [i.candidate.line_id,{plan:'',revision:''}]))
}
watch(group,clearSelection,{flush:'sync'})
watch(() => props.rules.find(r => r.id === rule.value)?.version, () => {
  candidates.value = []
  group.value = ''
  clearSelection()
}, {flush:'sync'})
function membership(i: PreviewItem) {
  if (!i.account_id || typeof i.candidate.listed !== 'boolean' || typeof i.candidate.group_listed !== 'boolean') return '成员未知'
  return i.candidate.listed && i.candidate.group_listed ? '已上架' : '未上架'
}
const seconds = ref('')
const busy = ref(false)
const message = ref('')
const items = ref<IntakeTrial[]>([])
const page = ref(1)
const total = ref(0)
const labels: Record<string,string> = { stopped:'已停止待审流转', queued:'等待质量执行器', running:'试测中',
  approved_pending_dispatch:'已批准待下发', rejected:'已驳回', invalidated:'已失效',
  testing:'等待后台复核', rechecking:'复核已到期', verified_rounds:'真实轮次已核验', manual_stop:'人工停止',
  result_unknown:'结果未知，请刷新核对', duplicate_or_scope:'重复线路或范围不符', checks_not_passed:'测项未通过',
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
async function refresh(next = historyPage.value) {
  items.value = []
  const result = await trials(next,stage.value)
  historyTotal.value = result.total
  historyPage.value = next
  items.value = result.items
}
function select(next: number) {
  group.value = ''
  clearSelection()
  const generation = epoch
  candidates.value = []
  total.value = 0
  if (!rule.value) return
  void run(async () => {
    const data = await previewRule(rule.value,{page:next,limit:100})
    if (generation !== epoch || data.rule_id !== rule.value) return
    version.value = data.rule_version
    candidates.value = data.items
    page.value = next
    total.value = data.total
  })
}
function submit() {
  const account = current.value?.account_id
  const chosen = members.value.filter(i => selected.value.includes(i.candidate.line_id))
  if (!account || !chosen.length || chosen.length>16 || !/^\d+$/.test(seconds.value) || Number(seconds.value)>604800) {
    message.value = '请选择同组 1 至 16 个模型，并填写 0 至 604800 秒观察期。'
    return
  }
  const batch = chosen.map(i => {
    const draft = drafts.value[i.candidate.line_id]!
    return {rule_id:rule.value,rule_version:version.value,line_id:i.candidate.line_id,quote_id:i.candidate.quote_id ?? '',
      plan_key:draft.plan.trim(),plan_version:Number(draft.revision),observation_seconds:Number(seconds.value)}
  })
  if (batch.some(i => !i.plan_key || !i.quote_id || !Number.isSafeInteger(i.plan_version) || i.plan_version<1)) {
    message.value='每个模型都需要有效报价、独立的方案键和正整数版本。'
    return
  }
  const generation = epoch
  receipts.value = []
  void run(async () => {
    const result = await batchTrials(account,group.value,batch)
    if (generation !== epoch) return
    receipts.value = chosen.map((i,index) => {
      const r = result.items[index]
      const reason = r?.blocked
      const text = reason ? (Array.isArray(reason) ? reason.map(reasonLabel).join('、') : labels[reason] ?? reason)
        : r?.job_id ? (r.reused ? '重复，保留原记录' : '已受理') : '结果未知'
      return `${i.candidate.model_key}：${text}`
    })
    await refresh(1)
  })
}
onMounted(() => void run(refresh))
</script>
<template>
  <section class="mb-5 space-y-3 border-b pb-4 text-sm" aria-label="正式试测中转区" :aria-busy="busy">
    <div class="flex flex-wrap items-center justify-between"><h3 class="font-semibold">正式试测中转区 · 共 {{ historyTotal }} 条</h3>
      <select v-model="stage" aria-label="中转状态" :disabled="busy" class="rounded-md border bg-background p-2" @change="run(() => refresh(1))">
        <option value="">全部状态</option><option v-for="s in ['queued','running','testing','observing','pending_review','approved_pending_dispatch','rejected','invalidated','rechecking','blocked','failed','stopped']" :key="s" :value="s">{{ labels[s] }}</option>
      </select>
      <Button variant="ghost" size="sm" :disabled="busy" @click="run(refresh)"><RefreshCw aria-hidden="true" />刷新清单</Button></div>
    <details><summary class="cursor-pointer py-2">从已启用规则选择模型</summary>
      <form class="grid gap-3 sm:grid-cols-2" @submit.prevent="submit">
        <label>规则与目标<select v-model="rule" :disabled="busy" class="block h-10 w-full rounded-md border bg-background" @change="select(1)"><option value="">请选择</option>
          <option v-for="r in rules.filter(r => r.enabled)" :key="r.id" :value="r.id">{{ r.name }} · {{ r.target.instance_id }}/{{ r.target.group_id }}</option></select></label>
        <label>账号 / 原组<select v-model="group" :disabled="busy" class="block h-10 w-full rounded-md border bg-background"><option value="">请选择</option>
          <option v-for="i in groups" :key="i.candidate.group_id" :value="i.candidate.group_id">{{ i.account_id }} / {{ i.candidate.group_name }} · {{ i.upstream_key }}</option></select></label>
        <p v-if="rule && !busy && !groups.length" class="sm:col-span-2">本页没有明确归属的账号组。公开参考与未知成员不计试测失败。</p>
        <div v-if="total>100" class="sm:col-span-2"><Button type="button" variant="ghost" :disabled="busy || page<=1" @click="select(page-1)">上一页</Button>候选第 {{ page }} 页<Button type="button" variant="ghost" :disabled="busy || page*100>=total" @click="select(page+1)">下一页</Button></div>
        <fieldset v-for="i in members" :key="i.candidate.line_id" :disabled="busy" class="grid gap-2 border-t py-2 sm:col-span-2 sm:grid-cols-3">
          <label class="break-all"><input v-model="selected" type="checkbox" :value="i.candidate.line_id" :disabled="!i.eligible || membership(i)!=='已上架' || !i.candidate.quote_id" /> {{ i.candidate.model_key }} · {{ membership(i) }} {{ i.reasons.map(reasonLabel).join('、') }}</label>
          <template v-if="selected.includes(i.candidate.line_id)">
            <label>正式方案键<Input v-model="drafts[i.candidate.line_id]!.plan" /></label>
            <label>版本<Input v-model="drafts[i.candidate.line_id]!.revision" inputmode="numeric" /></label>
          </template>
        </fieldset>
        <label>通过后观察秒数<Input v-model="seconds" inputmode="numeric" /></label>
        <Button type="submit" class="self-end" :disabled="busy || !selected.length || selected.length>16"><Play aria-hidden="true" />提交 {{ selected.length }} 个模型试测</Button>
      </form>
    </details>
    <p role="status">{{ busy ? '正在核对…' : message }}</p>
    <ul aria-live="polite"><li v-for="(receipt,n) in receipts" :key="n">{{ receipt }}</li></ul>
    <p v-if="!busy && !items.length && !message" class="text-muted-foreground">暂无正式试测记录</p>
    <div v-for="item in items" :key="item.job_id" class="flex flex-wrap items-center justify-between gap-2 border-t py-2">
      <div class="min-w-0 break-all"><strong>{{ item.model }} · {{ labels[item.state] ?? item.state }}</strong>
        <p>{{ item.account }} / {{ item.group }} · {{ item.plan }} · {{ labels[item.reason] ?? item.reason }}</p>
        <p>方案 v{{ item.version }} · 目标 {{ item.target.instance_id }}/{{ item.target.group_id }} · 轮次证据 {{ item.rounds?.join('、') || '暂无' }}</p>
        <p>规则 {{ item.rule_id }} v{{ item.rule_version }} · 折算 {{ item.price }}× · 报价 {{ item.quote_id }}</p>
        <p v-if="item.decision">{{ item.decision === 'approve' ? '批准记录（未下发）' : '驳回记录' }} · 用户 {{ item.reviewer }} · {{ formatTimestamp(item.decided_at) }} · {{ item.decision_reason || '无备注' }}</p>
        <p>观察 {{ item.seconds }} 秒 · {{ item.start ? formatTimestamp(item.start) : '尚未开始' }} 至 {{ item.end ? formatTimestamp(item.end) : '未定' }}</p></div>
      <DispatchCheckDialog v-if="item.decision && item.can_decide" :job="item.job_id" />
      <Button v-if="item.can_decide && item.state === 'pending_review'" size="sm" :disabled="busy" @click="review=item; note=''; failure=''">审核模型</Button>
      <Button v-if="!['stopped','rejected','invalidated','failed','blocked'].includes(item.state)" variant="outline" size="sm" :disabled="busy" @click="run(async () => { await stopTrial(item.job_id); await refresh() })"><Ban aria-hidden="true" />停止流转</Button>
    </div>
    <Dialog :open="!!review" @update:open="open => { if (!open && !busy) review=null }">
      <DialogContent v-if="review" class="max-h-[85dvh] overflow-auto break-all p-5">
        <DialogTitle>审核 {{ review.model }}</DialogTitle>
        <DialogDescription>{{ review.account }} / {{ review.group }} · 目标 {{ review.target.instance_id }}/{{ review.target.group_id }}</DialogDescription>
        <p>厂商 {{ review.vendor }} · {{ review.tags.join('、') }} · 折算 {{ review.price }}×</p>
        <p>规则 {{ review.rule_id }} v{{ review.rule_version }} · {{ review.plan }} v{{ review.version }} · 证据 {{ review.rounds?.join('、') }}</p>
        <p>观察 {{ formatTimestamp(review.start) }} 至 {{ formatTimestamp(review.end) }}</p>
        <label>原因（驳回必填）<Input v-model="note" :disabled="busy" /></label>
        <p v-if="failure" role="alert" class="text-danger">{{ failure }}</p>
        <div class="flex flex-wrap justify-end gap-2">
          <Button variant="ghost" :disabled="busy" @click="review=null">取消</Button>
          <Button variant="outline" :disabled="busy" @click="decide('reject')"><X aria-hidden="true" />驳回</Button>
          <Button :disabled="busy" @click="decide('approve')"><Check aria-hidden="true" />{{ busy ? '复核中…' : '批准待下发' }}</Button>
        </div>
      </DialogContent>
    </Dialog>
    <nav v-if="historyPage>1 || historyTotal>25" aria-label="中转清单分页" class="flex items-center gap-3">
      <Button variant="outline" size="sm" :disabled="busy || historyPage<=1" @click="run(() => refresh(historyPage-1))">上一页</Button>
      第 {{ historyPage }} 页
      <Button variant="outline" size="sm" :disabled="busy || historyPage*25>=historyTotal" @click="run(() => refresh(historyPage+1))">下一页</Button>
    </nav>
  </section>
</template>
