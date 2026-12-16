<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ClipboardCheck, RefreshCw } from '@lucide/vue'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { preflight, type DispatchCheck } from '@/api/intake'
import { reasonLabel } from '@/lib/intake-format'

const props = defineProps<{ job?: string }>()
const open = ref(false)
const busy = ref(false)
const failed = ref(false)
const rows = ref<DispatchCheck[]>([])
const total = ref(0)
const page = ref(1)
const labels = { proposed:'本地拟新增', unverified:'绑定意图待核实', invalid:'已失效', conflict:'目标冲突' }
const groups = computed(() => {
  const result = new Map<string,DispatchCheck[]>()
  for (const item of rows.value) {
    const key = JSON.stringify([item.account,item.group,item.target.instance_id,item.target.group_id])
    const list = result.get(key) ?? []
    list.push(item)
    result.set(key,list)
  }
  return [...result].map(([key,list]) => ({key,list,first:list[0]!}))
})
let epoch = 0
async function load(next: number) {
  const seq = ++epoch
  busy.value = true
  failed.value = false
  rows.value = []
  try {
    const value = await preflight(next,props.job)
    if (seq !== epoch) return
    rows.value = value.items
    total.value = value.total
    page.value = next
  } catch { if (seq === epoch) failed.value = true }
  finally { if (seq === epoch) busy.value = false }
}
watch([open,()=>props.job], () => { epoch++; if (open.value) void load(1) })
</script>
<template>
  <Button size="sm" variant="outline" @click="open=true"><ClipboardCheck aria-hidden="true" />{{ job ? '下发前核对' : '渠道归属核对' }}</Button>
  <Dialog v-model:open="open">
    <DialogContent class="max-h-[85dvh] w-[min(94vw,48rem)] overflow-auto p-5 text-sm">
      <DialogTitle>下发前核对</DialogTitle>
      <DialogDescription>本地审批记录 · 未下发。缺少 NewAPI-Mao #446 托管归属契约及当前渠道和绑定代次的可信回读。</DialogDescription>
      <p class="text-warning">归属待核实，禁止写入。手工维护、其他维护者及人工停用渠道均受保护。</p>
      <Button size="sm" variant="ghost" :disabled="busy" @click="load(page)"><RefreshCw aria-hidden="true" />重新核对</Button>
      <p v-if="busy" role="status">正在复核审批与试测证据…</p>
      <p v-else-if="failed" role="alert">核对未完成，请检查权限后重试。</p>
      <template v-else>
        <p v-if="!rows.length">暂无可查看的本地决定。</p>
        <section v-for="g in groups" :key="g.key" class="space-y-2 break-all border-t pt-3">
          <h3 class="font-semibold">账号 {{ g.first.account }} · 原组 {{ g.first.upstream }}</h3>
          <p>审批目标 {{ g.first.target.instance_id }} / {{ g.first.target.group_id }} · 渠道及代次未知</p>
          <div v-for="item in g.list" :key="item.job" class="border-l-2 pl-3">
            <strong>{{ item.model }} · {{ labels[item.state] }}</strong>
            <p class="text-xs text-muted-foreground">线路 {{ item.line }} · 折算 {{ item.price }}× · 轮次证据 {{ item.rounds?.join('、') || '缺失' }}</p>
            <p v-for="reason in item.reasons" :key="reason" class="text-danger">{{ /^[a-z_]+$/.test(reason) ? reasonLabel(reason) : reason }}</p>
          </div>
        </section>
        <nav v-if="!job" class="flex flex-wrap items-center gap-2"><Button variant="outline" size="sm" :disabled="page<=1" @click="load(page-1)">上一页</Button>第 {{ page }} 页 · 共 {{ total }} 条<Button variant="outline" size="sm" :disabled="page*20>=total" @click="load(page+1)">下一页</Button></nav>
      </template>
      <Button variant="ghost" @click="open=false">关闭</Button>
    </DialogContent>
  </Dialog>
</template>
