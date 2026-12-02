<script setup lang="ts">
import { computed, ref } from 'vue'
import { LoaderCircle, Save } from '@lucide/vue'
import type { GroupInfo, TagItem } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { positiveSuggestionKeys } from '@/lib/catalog-format'

const props = defineProps<{
  group: GroupInfo
  categories: string[]
  tags: TagItem[]
  saving?: boolean
}>()

const emit = defineEmits<{
  save: [payload: { categoryKey: string; tagKeys: string[] }]
  cancel: []
}>()

const draftCategory = ref(props.group.category_key ?? '')
const selected = ref<string[]>([...props.group.confirmed_tag_keys])

const categoryOptions = computed(() => {
  const seen = new Set<string>()
  const result: string[] = []
  for (const key of [props.group.category_key, ...props.categories]) {
    if (!key || seen.has(key)) continue
    seen.add(key)
    result.push(key)
  }
  return result
})

// 一个分组只属于一个分类：切换分类时去掉不属于该分类的标签，避免提交必然失败的组合。
function setCategory(key: string) {
  draftCategory.value = key
  const allowed = new Set(
    props.tags.filter((tag) => tag.category_key === key).map((tag) => tag.key),
  )
  selected.value = selected.value.filter((tagKey) => allowed.has(tagKey))
}

// 建议是对象数组，只有 verdict=match 才能作为候选；
// 不匹配（no_match）和证据不足（insufficient）只作参考，不能当成标签。
// 已确认的标签保留历史，即使当前建议不再匹配也仍然显示。
const positiveKeys = computed(() => new Set(positiveSuggestionKeys(props.group.suggested_tag_keys)))

const tagOptions = computed(() => {
  const confirmed = new Set(props.group.confirmed_tag_keys)
  return props.tags.filter((tag) => {
    if (tag.category_key !== draftCategory.value) return false
    if (confirmed.has(tag.key)) return true
    if (!tag.active) return false
    return positiveKeys.value.has(tag.key)
  })
})

function isSelected(key: string): boolean {
  return selected.value.includes(key)
}

function toggle(key: string, value: boolean | 'indeterminate') {
  const checked = value === true
  selected.value = checked
    ? Array.from(new Set([...selected.value, key]))
    : selected.value.filter((entry) => entry !== key)
}

function save() {
  if (!draftCategory.value || props.saving) return
  emit('save', { categoryKey: draftCategory.value, tagKeys: [...selected.value] })
}
</script>

<template>
  <form class="mt-3 space-y-3 rounded-md border bg-background p-3" @submit.prevent="save">
    <fieldset>
      <legend class="text-sm font-medium text-foreground">用途分类</legend>
      <p class="mt-0.5 text-xs text-muted-foreground">
        一个分组只属于一个分类；确认值不会被后续建议覆盖。
      </p>
      <div v-if="categoryOptions.length" class="mt-2 flex flex-wrap gap-2">
        <label
          v-for="key in categoryOptions"
          :key="key"
          class="inline-flex min-h-9 cursor-pointer items-center gap-2 rounded-md border border-border bg-card px-3 py-1 text-sm has-[:checked]:border-primary has-[:checked]:bg-accent has-[:checked]:text-accent-foreground"
        >
          <input
            type="radio"
            name="group-category"
            class="sr-only"
            :value="key"
            :checked="draftCategory === key"
            @change="setCategory(key)"
          />
          <code class="text-xs">{{ key }}</code>
        </label>
      </div>
      <p v-else class="mt-2 text-sm text-muted-foreground">
        还没有可用的用途分类。先在「稳定标签」里创建标签，再回到这里确认分类。
      </p>
    </fieldset>

    <fieldset>
      <legend class="text-sm font-medium text-foreground">细标签</legend>
      <p class="mt-0.5 text-xs text-muted-foreground">
        只有匹配（match）的建议和已确认标签可以作为候选；不匹配与证据不足只作参考。
      </p>
      <div v-if="tagOptions.length" class="mt-2 grid gap-2 sm:grid-cols-2">
        <label
          v-for="tag in tagOptions"
          :key="tag.key"
          class="flex items-start gap-2 rounded-md border border-border bg-card p-2"
          :class="!tag.active && 'opacity-70'"
        >
          <Checkbox
            :model-value="isSelected(tag.key)"
            :disabled="!tag.active && !isSelected(tag.key)"
            @update:model-value="(value) => toggle(tag.key, value)"
          />
          <span class="min-w-0">
            <span class="block text-sm text-foreground">{{ tag.name }}</span>
            <span class="block font-mono text-xs break-all text-muted-foreground">{{ tag.key }}</span>
            <span v-if="!tag.active" class="mt-1 inline-block text-xs text-warning">已停用</span>
          </span>
        </label>
      </div>
      <p v-else class="mt-2 text-sm text-muted-foreground">
        当前分类没有可确认的匹配建议；未匹配或证据不足的建议不能作为标签。
      </p>
    </fieldset>

    <p class="text-xs text-muted-foreground">
      只修改本系统的分类与标签，不改原站分组名、描述、调度或路由。
    </p>

    <div class="flex flex-wrap gap-2">
      <Button type="submit" size="sm" :disabled="!draftCategory || saving">
        <LoaderCircle
          v-if="saving"
          class="size-4 animate-spin motion-reduce:animate-none"
          aria-hidden="true"
        />
        <Save v-else aria-hidden="true" />
        {{ saving ? '保存中' : '保存分类' }}
      </Button>
      <Button type="button" variant="ghost" size="sm" :disabled="saving" @click="emit('cancel')">
        取消
      </Button>
    </div>
  </form>
</template>
