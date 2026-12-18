<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Eye, LoaderCircle, TriangleAlert } from '@lucide/vue'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from '@/components/ui/dialog'
import type { PreviewState } from '@/composables/useIntake'
import { describeIntakeError, isIntakeRetryable } from '@/lib/intake-error'
import { formatSnapshot, reasonLabel } from '@/lib/intake-format'

// 预览是只读的：这里没有任何写操作入口，命中、可入队与原因逐条列出。
// 原因码由后端给出；命中的分组数、可入队与受阻数量同样取自后端。
const props = defineProps<{
  open: boolean
  state: PreviewState
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  retry: [ruleId: string]
  page: [page: number]
}>()

const ready = computed(() => (props.state.phase === 'ready' ? props.state.preview : null))

const candidates = computed(() =>
  (ready.value?.items ?? []).map((item) => ({
    key: item.candidate.line_id,
    vendor: item.vendor || '未分类',
    account: item.account_id,
    original: item.upstream_key,
    tags: item.candidate.confirmed_tags ?? [],
    quote: item.candidate.quote,
    targets: item.targets ?? [],
    hidden: item.hidden_conflict,
    modelName:
      (typeof item.candidate.model_name === 'string' && item.candidate.model_name.trim()) ||
      item.candidate.model_key,
    modelKey: item.candidate.model_key,
    siteName: typeof item.candidate.site_name === 'string' ? item.candidate.site_name : item.candidate.site_id,
    groupName: typeof item.candidate.group_name === 'string' ? item.candidate.group_name : item.candidate.group_id,
    matched: item.matched,
    eligible: item.eligible,
    reasons: item.reasons,
    conflicts: item.conflicts,
    suggestedOnly: item.suggested_only,
    multiplier: item.effective_multiplier,
  })),
)

const selectedTag = ref('')
const selectedVendor = ref('')
const maximum = ref('')
const keyword = ref('')
watch(() => ready.value?.rule_id, () => {
  selectedVendor.value = selectedTag.value = maximum.value = keyword.value = ''
})
const vendors = computed(() => [...new Set(candidates.value.map(row => row.vendor))])
const availableTags = computed(() => [...new Set(candidates.value.flatMap(row => row.tags))])
const rows = computed(() => candidates.value.filter(row => {
  if (selectedVendor.value && row.vendor !== selectedVendor.value) return false
  if (selectedTag.value && !row.tags.includes(selectedTag.value)) return false
  if (maximum.value !== '' && (row.multiplier == null || Number(row.multiplier) > Number(maximum.value))) return false
  return [row.modelName, row.siteName, row.groupName].join(' ').toLowerCase().includes(keyword.value.trim().toLowerCase())
}))
function errorCopy() {
  return describeIntakeError(props.state.phase === 'error' ? props.state.error : null)
}
</script>

<template>
  <Dialog :open="open" @update:open="emit('update:open', $event)">
    <DialogContent class="w-[min(94vw,60rem)]">
      <div class="grid gap-4 p-5">
        <header class="grid gap-1 pr-8">
          <DialogTitle>规则预览</DialogTitle>
          <DialogDescription>
            只读预览，入队前重新核对资格。
          </DialogDescription>
        </header>

        <div
          v-if="state.phase === 'loading'"
          role="status"
          class="flex items-center gap-2 rounded-md border bg-card p-4 text-sm text-muted-foreground"
        >
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在计算命中与拦截原因…
        </div>

        <Alert v-else-if="state.phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ errorCopy().title }}</AlertTitle>
            <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
            <div v-if="isIntakeRetryable(state.error)" class="mt-2">
              <Button variant="outline" size="sm" @click="emit('retry', state.ruleId)">
                重新预览
              </Button>
            </div>
          </div>
        </Alert>

        <template v-else-if="ready">
          <div class="flex flex-wrap items-center gap-2 text-sm">
            <input v-model="keyword" type="search" aria-label="搜索本页候选" placeholder="搜索本页站点、分组或模型" class="h-10 min-w-48 flex-1 rounded-lg border bg-card px-3" />
            <input v-model="maximum" type="number" aria-label="本页倍率上限" min="0" step="any" placeholder="倍率上限" class="h-10 w-32 rounded-lg border bg-card px-3" />
            <Button variant="outline" @click="keyword = ''; selectedTag = ''; selectedVendor = ''; maximum = ''">重置</Button>
          </div>
          <div v-if="vendors.length > 1 || selectedVendor" class="flex flex-wrap items-center gap-1" role="group" aria-label="本页厂商">
            <span class="mr-1 text-xs text-muted-foreground">厂商</span>
            <Button v-for="vendor in ['', ...vendors]" :key="vendor" variant="ghost" size="sm" :aria-pressed="vendor === selectedVendor"
              class="aria-pressed:bg-primary/10 aria-pressed:text-primary" @click="selectedVendor = vendor">{{ vendor || '全部' }}</Button>
          </div>
          <div v-if="availableTags.length" class="flex flex-wrap items-center gap-1" aria-label="本页已确认标签">
            <Button v-for="tag in availableTags" :key="tag" variant="ghost" size="sm" :aria-pressed="tag === selectedTag"
              class="aria-pressed:bg-primary/10 aria-pressed:text-primary" @click="selectedTag = tag === selectedTag ? '' : tag">{{ tag }}</Button>
          </div>
          <dl class="grid grid-cols-2 gap-2 sm:grid-cols-4">
            <div class="rounded-md border bg-card p-3">
              <dt class="text-xs text-muted-foreground">规则版本</dt>
              <dd class="mt-0.5 text-sm font-semibold tabular-nums">v{{ ready.rule_version }}</dd>
            </div>
            <div class="rounded-md border bg-card p-3">
              <dt class="text-xs text-muted-foreground">命中分组</dt>
              <dd class="mt-0.5 text-sm font-semibold tabular-nums">{{ ready.matched_groups }}</dd>
            </div>
            <div class="rounded-md border bg-card p-3">
              <dt class="text-xs text-muted-foreground">可入队模型</dt>
              <dd class="mt-0.5 text-sm font-semibold tabular-nums">{{ ready.eligible_models }}</dd>
            </div>
            <div class="rounded-md border bg-card p-3">
              <dt class="text-xs text-muted-foreground">不可入队模型</dt>
              <dd class="mt-0.5 text-sm font-semibold tabular-nums">{{ ready.blocked_models }}</dd>
            </div>
          </dl>

          <p v-if="ready.simulated" class="text-xs text-muted-foreground">
            当前目录快照的只读试算，未执行试测。规则或报价变化后请重新预览。
            <Button variant="ghost" size="sm" @click="emit('retry', ready.rule_id)">重新试算</Button>
          </p>
          <p class="text-xs text-muted-foreground">
            规则的用途分类、筛选与折叠只影响浏览，不改变这里的匹配范围。
            浏览列表时只看当前页，但上方计数覆盖完整目录。
          </p>

          <div
            v-if="rows.length === 0"
            class="rounded-md border border-dashed bg-card p-6 text-center"
          >
            <p class="font-medium">当前规则没有命中任何模型线路</p>
            <p class="mt-1 text-sm text-muted-foreground">
              核对标签、匹配方式、目标实例/分组与倍率上限后重新预览。
            </p>
          </div>

          <div v-else class="max-h-[50dvh] overflow-auto rounded-md border">
            <table class="w-full min-w-[44rem] border-collapse text-sm">
              <caption class="sr-only">
                预览命中结果：区分可入队、命中但被拦截与未命中；每条都给出原因码。
              </caption>
              <thead class="sticky top-0 bg-muted/90 text-left text-xs text-muted-foreground backdrop-blur">
                <tr>
                  <th scope="col" class="px-3 py-2 font-medium">模型</th>
                  <th scope="col" class="px-3 py-2 font-medium">站点与分组</th>
                  <th scope="col" class="px-3 py-2 font-medium">倍率</th>
                  <th scope="col" class="px-3 py-2 font-medium">结果</th>
                  <th scope="col" class="px-3 py-2 font-medium">原因</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="row in rows"
                  :key="row.key"
                  class="border-t align-top"
                  :class="row.eligible ? '' : 'bg-muted/30'"
                >
                  <td class="px-3 py-2">
                    <p class="font-medium">{{ row.modelName }}</p>
                    <p class="font-mono text-xs break-all text-muted-foreground">{{ row.modelKey }}</p>
                  </td>
                  <td class="px-3 py-2">
                    <p>{{ row.siteName }}</p>
                    <p class="text-xs text-muted-foreground">{{ row.groupName }}</p>
                    <p class="break-all text-xs">{{ row.account ? `账号 ${row.account}` : '站点目录' }} · 原组 {{ row.original ?? '未知' }}</p>
                    <p class="text-xs">已确认标签：{{ row.tags.join('、') || '无' }}</p>
                  </td>
                  <td class="px-3 py-2 tabular-nums">
                    <strong>{{ row.multiplier ? `${row.multiplier}×` : '折算未知' }}</strong>
                    <template v-if="row.quote">
                      <p class="text-xs">标称 {{ formatSnapshot(row.quote.nominal_multiplier) }}</p>
                      <p class="text-xs">{{ row.quote.already_effective ? '已折算' : `实付 ¥${row.quote.paid_cny ?? '未知'} / 额度 $${row.quote.credited_usd ?? '未知'}` }}</p>
                      <p class="text-xs">{{ row.quote.currency ?? '未知' }} / {{ row.quote.billing_unit ?? '基准未知' }}</p>
                      <p v-if="row.quote.valid_until" class="text-xs">有效至 {{ row.quote.valid_until }}</p>
                    </template>
                  </td>
                  <td class="px-3 py-2">
                    <Badge v-if="row.eligible" variant="success">可入队</Badge>
                    <Badge v-else-if="row.matched" variant="warning">
                      <Eye aria-hidden="true" />
                      命中但被拦截
                    </Badge>
                    <Badge v-else variant="neutral">未命中</Badge>
                    <p v-if="row.suggestedOnly" class="mt-1 text-xs text-muted-foreground">
                      仅建议标签命中
                    </p>
                  </td>
                  <td class="px-3 py-2">
                    <ul v-if="row.reasons.length" class="grid gap-1">
                      <li v-for="code in row.reasons" :key="code" class="text-xs">
                        <code class="text-foreground">{{ reasonLabel(code) }}</code>
                        <span class="ml-1 text-muted-foreground">{{ code }}</span>
                      </li>
                    </ul>
                    <p v-for="target in row.targets" :key="JSON.stringify(target)" class="break-all text-xs">目标：{{ target.instance_id }} / {{ target.group_id }}</p>
                    <p v-if="row.hidden" class="text-xs text-warning">另有无权查看的冲突目标</p>
                    <p v-if="row.conflicts.length" class="mt-1 text-xs text-warning">
                      冲突规则：{{ row.conflicts.join('、') }}
                    </p>
                    <span v-if="!row.reasons.length && !row.conflicts.length" class="text-xs text-muted-foreground">—</span>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>

          <nav
            v-if="ready.total > ready.limit"
            class="flex flex-wrap items-center justify-between gap-2 text-xs"
            aria-label="预览分页"
          >
            <p class="text-muted-foreground">
              共 {{ ready.total }} 条候选，第 {{ ready.page }} / {{ Math.ceil(ready.total / ready.limit) }} 页
            </p>
            <div class="flex gap-2">
              <Button
                variant="outline"
                size="sm"
                :disabled="ready.page <= 1""
                @click="emit('page', ready.page - 1)"
              >
                上一页
              </Button>
              <Button
                variant="outline"
                size="sm"
                :disabled="ready.page * ready.limit >= ready.total""
                @click="emit('page', ready.page + 1)"
              >
                下一页
              </Button>
            </div>
          </nav>
        </template>

        <footer class="flex justify-end">
          <DialogClose as-child>
            <Button variant="outline" type="button">关闭</Button>
          </DialogClose>
        </footer>
      </div>
    </DialogContent>
  </Dialog>
</template>
