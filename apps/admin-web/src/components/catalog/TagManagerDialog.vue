<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { LoaderCircle, Tags, TriangleAlert } from '@lucide/vue'
import type { CreateTagInput, TagItem } from '@/api/catalog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useCatalogRuleLabel } from '@/lib/catalog-rule-labels'
import type { TagState } from '@/composables/useCatalog'

const ruleLabel = useCatalogRuleLabel()

const props = defineProps<{
  open: boolean
  state: TagState
  categories?: { key: string; name: string }[]
  submitting?: boolean
  errorText?: string | null
}>()
const emit = defineEmits<{
  'update:open': [open: boolean]
  create: [input: CreateTagInput]
  retry: []
}>()
const ruleId = ref('r_' + crypto.randomUUID().replaceAll('-', ''))
const name = ref('')
const categoryKey = ref('')
const description = ref('')
const matchPrompt = ref('')
const excludePrompt = ref('')
const errors = ref<Partial<Record<'name' | 'categoryKey', string>>>({})
const categoryName = (key: string) => props.categories?.find(item => item.key === key)?.name ?? ruleLabel(key, '其他范围')
const grouped = computed(() => {
  const map = new Map<string, TagItem[]>()
  for (const tag of props.state.items) {
    const list = map.get(tag.category_key) ?? []
    list.push(tag)
    map.set(tag.category_key, list)
  }
  return [...map.entries()].map(([category, items]) => ({ category, items }))
})
watch(() => props.open, open => {
  if (open) return
  ruleId.value = 'r_' + crypto.randomUUID().replaceAll('-', '')
  name.value = ''
  categoryKey.value = ''
  description.value = ''
  matchPrompt.value = ''
  excludePrompt.value = ''
  errors.value = {}
})
function submit() {
  if (props.submitting) return
  const next: typeof errors.value = {}
  if (!name.value.trim()) next.name = '请填写标签名称。'
  if (!categoryKey.value) next.categoryKey = '请选择适用范围。'
  errors.value = next
  if (Object.keys(next).length) return
  const input: CreateTagInput = { key: ruleId.value, name: name.value.trim(), category_key: categoryKey.value }
  if (description.value.trim()) input.description = description.value.trim()
  if (matchPrompt.value.trim()) input.match_prompt = matchPrompt.value.trim()
  if (excludePrompt.value.trim()) input.exclude_prompt = excludePrompt.value.trim()
  emit('create', input)
}
const area = 'w-full rounded-md border border-input bg-card px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring'
</script>

<template>
  <Dialog :open="open" @update:open="value => emit('update:open', value)">
    <DialogContent class="max-w-2xl">
      <div class="space-y-4 p-5">
        <div>
          <DialogTitle>标签管理</DialogTitle>
          <DialogDescription>按适用范围查看标签，或创建一个供手动选择的标签。</DialogDescription>
        </div>
        <Alert v-if="errorText" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <AlertDescription>{{ errorText }}</AlertDescription>
        </Alert>
        <section aria-labelledby="tag-list-title">
          <div class="flex items-center justify-between gap-2">
            <h3 id="tag-list-title" class="text-sm font-semibold">现有标签（{{ state.items.length }}）</h3>
            <Button v-if="state.phase === 'error'" variant="outline" size="sm" @click="emit('retry')">重新载入</Button>
          </div>
          <p
            v-if="state.phase === 'loading'"
            role="status"
            class="mt-2 flex items-center gap-2 text-sm text-muted-foreground"
          >
            <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
            正在载入标签…
          </p>
          <p v-else-if="state.phase === 'error'" class="mt-2 text-sm text-danger">标签暂时无法载入，请重新载入。</p>
          <p v-else-if="state.phase === 'idle'" class="mt-2 text-sm text-muted-foreground">标签尚未读取。</p>
          <p v-else-if="!grouped.length" class="mt-2 text-sm text-muted-foreground">还没有标签。</p>
          <div v-else class="mt-2 max-h-56 space-y-3 overflow-y-auto pr-1">
            <div v-for="entry in grouped" :key="entry.category" class="space-y-1">
              <p class="text-xs font-medium text-muted-foreground">{{ categoryName(entry.category) }}</p>
              <ul class="divide-y rounded-md border">
                <li
                  v-for="tag in entry.items"
                  :key="tag.key"
                  class="flex items-center justify-between gap-2 px-3 py-2"
                >
                  <p class="break-words text-sm">{{ tag.name }}</p>
                  <Badge :variant="tag.active ? 'success' : 'neutral'">{{ tag.active ? '启用' : '已停用' }}</Badge>
                </li>
              </ul>
            </div>
          </div>
        </section>
        <form class="space-y-3 border-t pt-4" aria-label="创建手动标签" @submit.prevent="submit">
          <h3 class="text-sm font-semibold">创建标签</h3>
          <div class="space-y-1.5">
            <Label for="tag-category">适用范围</Label>
            <select
              id="tag-category"
              v-model="categoryKey"
              :class="area"
              :aria-invalid="errors.categoryKey ? 'true' : undefined"
            >
              <option value="">请选择</option>
              <option v-for="category in categories" :key="category.key" :value="category.key">{{ category.name }}</option>
            </select>
            <p v-if="!categories?.length" class="text-xs text-muted-foreground">请先到标签规则中添加范围，或等待范围读取完成。</p>
            <p v-if="errors.categoryKey" role="alert" class="text-sm text-danger">{{ errors.categoryKey }}</p>
          </div>
          <template v-if="categoryKey">
            <div class="space-y-1.5">
              <Label for="tag-name">标签名称</Label>
              <Input
                id="tag-name"
                v-model="name"
                maxlength="200"
                autocomplete="off"
                placeholder="例如 Pro、福利、稳定"
                :aria-invalid="errors.name ? 'true' : undefined"
              />
              <p v-if="errors.name" role="alert" class="text-sm text-danger">{{ errors.name }}</p>
            </div>
            <details class="space-y-3">
              <summary class="cursor-pointer text-sm font-medium">更多设置</summary>
              <div class="space-y-1.5">
                <Label for="tag-description">说明</Label>
                <Input id="tag-description" v-model="description" />
              </div>
              <div class="space-y-1.5">
                <Label for="tag-match">智能判断提示</Label>
                <textarea id="tag-match" v-model="matchPrompt" rows="2" :class="area" />
              </div>
              <div class="space-y-1.5">
                <Label for="tag-exclude">智能判断排除条件</Label>
                <textarea id="tag-exclude" v-model="excludePrompt" rows="2" :class="area" />
              </div>
            </details>
          </template>
          <div class="flex flex-wrap justify-end gap-2">
            <DialogClose as-child>
              <Button type="button" variant="ghost" :disabled="submitting">关闭</Button>
            </DialogClose>
            <Button type="submit" :disabled="submitting || !categories?.length">
              <LoaderCircle
                v-if="submitting"
                class="size-4 animate-spin motion-reduce:animate-none"
                aria-hidden="true"
              />
              <Tags v-else aria-hidden="true" />
              {{ submitting ? '创建中' : '创建标签' }}
            </Button>
          </div>
        </form>
      </div>
    </DialogContent>
  </Dialog>
</template>
