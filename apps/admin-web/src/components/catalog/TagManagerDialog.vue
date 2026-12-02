<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { LoaderCircle, Plus, Tags, TriangleAlert } from '@lucide/vue'
import type { CreateTagInput, TagItem } from '@/api/catalog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import type { TagState } from '@/composables/useCatalog'

const props = defineProps<{
  open: boolean
  state: TagState
  submitting?: boolean
  errorText?: string | null
}>()

const emit = defineEmits<{
  'update:open': [open: boolean]
  create: [input: CreateTagInput]
  retry: []
}>()

const KEY_PATTERN = /^[a-z0-9_]+$/

const key = ref('')
const name = ref('')
const categoryKey = ref('')
const description = ref('')
const matchPrompt = ref('')
const excludePrompt = ref('')
const errors = ref<Partial<Record<'key' | 'name' | 'categoryKey', string>>>({})

watch(
  () => props.open,
  (open) => {
    if (open) return
    key.value = ''
    name.value = ''
    categoryKey.value = ''
    description.value = ''
    matchPrompt.value = ''
    excludePrompt.value = ''
    errors.value = {}
  },
)

const grouped = computed(() => {
  const map = new Map<string, TagItem[]>()
  for (const tag of props.state.items) {
    const list = map.get(tag.category_key) ?? []
    list.push(tag)
    map.set(tag.category_key, list)
  }
  return [...map.entries()].map(([category, items]) => ({ category, items }))
})

function submit() {
  if (props.submitting) return
  const next: Partial<Record<'key' | 'name' | 'categoryKey', string>> = {}
  const cleanKey = key.value.trim()
  const cleanName = name.value.trim()
  const cleanCategory = categoryKey.value.trim()

  if (!cleanKey) next.key = '填写稳定键。'
  else if (!KEY_PATTERN.test(cleanKey)) next.key = '稳定键只能使用小写字母、数字和下划线。'

  if (!cleanName) next.name = '填写标签显示名。'
  if (!cleanCategory) next.categoryKey = '填写所属用途分类的稳定键。'

  errors.value = next
  if (next.key || next.name || next.categoryKey) return

  const input: CreateTagInput = {
    key: cleanKey,
    name: cleanName,
    category_key: cleanCategory,
  }
  if (description.value.trim()) input.description = description.value.trim()
  if (matchPrompt.value.trim()) input.match_prompt = matchPrompt.value.trim()
  if (excludePrompt.value.trim()) input.exclude_prompt = excludePrompt.value.trim()
  emit('create', input)
}
</script>

<template>
  <Dialog :open="open" @update:open="(value) => emit('update:open', value)">
    <DialogContent class="max-w-2xl">
      <div class="space-y-4 p-5">
        <div>
          <DialogTitle>稳定标签</DialogTitle>
          <DialogDescription>
            标签与用途分类共用稳定键；键创建后不改，不接受覆盖同键。停用的标签保留历史，但不再参与新分析。
          </DialogDescription>
        </div>

        <Alert v-if="errorText" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <AlertDescription>{{ errorText }}</AlertDescription>
        </Alert>

        <section aria-labelledby="tag-list-title">
          <div class="flex items-center justify-between gap-2">
            <h3 id="tag-list-title" class="text-sm font-semibold text-foreground">
              现有标签（{{ state.items.length }}）
            </h3>
            <Button
              v-if="state.phase === 'error'"
              variant="outline"
              size="sm"
              @click="emit('retry')"
            >
              重新载入
            </Button>
          </div>

          <p v-if="state.phase === 'loading'" class="mt-2 flex items-center gap-2 text-sm text-muted-foreground">
            <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
            正在载入标签…
          </p>
          <p v-else-if="state.phase === 'error'" class="mt-2 text-sm text-danger">
            标签暂时无法载入；仍可尝试创建新标签。
          </p>
          <p v-else-if="state.phase === 'idle'" class="mt-2 text-sm text-muted-foreground">
            载入管理员访问令牌后显示现有标签。
          </p>
          <p v-else-if="grouped.length === 0" class="mt-2 text-sm text-muted-foreground">
            还没有标签。用下面的表单创建第一个稳定标签。
          </p>
          <div v-else class="mt-2 max-h-56 space-y-3 overflow-y-auto pr-1">
            <div v-for="entry in grouped" :key="entry.category" class="space-y-1">
              <p class="text-xs font-medium text-muted-foreground">
                分类 <code>{{ entry.category || '未分类' }}</code>
              </p>
              <ul class="divide-y rounded-md border">
                <li
                  v-for="tag in entry.items"
                  :key="tag.key"
                  class="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
                >
                  <div class="min-w-0">
                    <p class="text-sm text-foreground">{{ tag.name }}</p>
                    <p class="font-mono text-xs break-all text-muted-foreground">{{ tag.key }}</p>
                  </div>
                  <Badge :variant="tag.active ? 'success' : 'neutral'">
                    {{ tag.active ? '启用' : '已停用' }}
                  </Badge>
                </li>
              </ul>
            </div>
          </div>
        </section>

        <form class="space-y-3 border-t pt-4" @submit.prevent="submit">
          <h3 class="text-sm font-semibold text-foreground">创建标签</h3>

          <div class="grid gap-3 sm:grid-cols-2">
            <div class="space-y-1.5">
              <Label for="tag-key">稳定键</Label>
              <Input
                id="tag-key"
                v-model="key"
                autocomplete="off"
                spellcheck="false"
                placeholder="例如 codex_plus"
                :aria-invalid="errors.key ? 'true' : undefined"
                :aria-describedby="errors.key ? 'tag-key-error' : 'tag-key-hint'"
              />
              <p id="tag-key-hint" class="text-xs text-muted-foreground">小写字母、数字和下划线，全局唯一。</p>
              <p v-if="errors.key" id="tag-key-error" class="text-sm text-danger">{{ errors.key }}</p>
            </div>
            <div class="space-y-1.5">
              <Label for="tag-name">显示名</Label>
              <Input
                id="tag-name"
                v-model="name"
                autocomplete="off"
                placeholder="例如 Codex Plus"
                :aria-invalid="errors.name ? 'true' : undefined"
                :aria-describedby="errors.name ? 'tag-name-error' : undefined"
              />
              <p v-if="errors.name" id="tag-name-error" class="text-sm text-danger">{{ errors.name }}</p>
            </div>
          </div>

          <div class="space-y-1.5">
            <Label for="tag-category">所属用途分类键</Label>
            <Input
              id="tag-category"
              v-model="categoryKey"
              autocomplete="off"
              spellcheck="false"
              placeholder="例如 codex"
              :aria-invalid="errors.categoryKey ? 'true' : undefined"
              :aria-describedby="errors.categoryKey ? 'tag-category-error' : undefined"
            />
            <p v-if="errors.categoryKey" id="tag-category-error" class="text-sm text-danger">
              {{ errors.categoryKey }}
            </p>
          </div>

          <div class="space-y-1.5">
            <Label for="tag-description">说明（可选）</Label>
            <Input id="tag-description" v-model="description" autocomplete="off" />
          </div>

          <div class="grid gap-3 sm:grid-cols-2">
            <div class="space-y-1.5">
              <Label for="tag-match">匹配提示词（可选）</Label>
              <textarea
                id="tag-match"
                v-model="matchPrompt"
                rows="2"
                class="w-full rounded-md border border-input bg-card px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
              />
            </div>
            <div class="space-y-1.5">
              <Label for="tag-exclude">排除条件（可选）</Label>
              <textarea
                id="tag-exclude"
                v-model="excludePrompt"
                rows="2"
                class="w-full rounded-md border border-input bg-card px-3 py-2 text-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
              />
            </div>
          </div>

          <div class="flex flex-wrap justify-end gap-2">
            <DialogClose as-child>
              <Button type="button" variant="ghost" :disabled="submitting">关闭</Button>
            </DialogClose>
            <Button type="submit" :disabled="submitting">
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
