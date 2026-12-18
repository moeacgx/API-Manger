<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { saveClassification, type GroupCatalogRow, type TagItem } from '@/api/catalog'
import { matchTag, type TagMatch } from '@/api/taxonomy'
import { Button } from '@/components/ui/button'
import { describeCatalogError } from '@/lib/catalog-error'

const props = defineProps<{ row: GroupCatalogRow; tags: TagItem[]; version: number | null }>()
const emit = defineEmits<{ saved: []; settings: [] }>()
const result = ref<TagMatch | null>(null)
const failure = ref('')
const busy = ref(false)
const retry = ref(0)
const choices = computed(() => props.tags.filter(tag => tag.active && (!props.row.category_key || props.row.category_key === tag.category_key)))
const candidate = computed(() => choices.value.find(tag => tag.key === (result.value?.suggestion ?? result.value?.tag)))
watch([() => props.version, () => props.row, retry], async (_, __, cleanup) => {
  result.value = null
  busy.value = false
  failure.value = ''
  const { row, version } = props
  if (!version || !row.group_id || !row.group_version || row.tag_keys.length || (!row.matched_tag && !row.tag_pending)) return
  const controller = new AbortController()
  cleanup(() => controller.abort())
  busy.value = true
  try {
    const data = await matchTag({ group_id: row.group_id, expected_group_version: row.group_version,
      expected_policy_version: version }, controller.signal)
    if (!controller.signal.aborted) result.value = data
  } catch (error) {
    if (!controller.signal.aborted) failure.value = describeCatalogError(error).title
  } finally {
    if (!controller.signal.aborted) busy.value = false
  }
}, { immediate: true })
async function accept(tag: TagItem) {
  const { row, version } = props
  if (busy.value || !version || !row.group_id || !row.group_version || row.tag_keys.length) return
  busy.value = true
  failure.value = ''
  try {
    await saveClassification(row.group_id, { expected_version: row.group_version,
      expected_policy_version: version, category_key: tag.category_key, tag_keys: [tag.key] })
    emit('saved')
  } catch (error) {
    failure.value = describeCatalogError(error).title
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="grid gap-2 rounded-lg border bg-card p-3 text-sm">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <strong>分组标签</strong>
      <Button type="button" variant="ghost" size="sm" :disabled="busy" @click="emit('settings')">配置规则</Button>
    </div>
    <p v-if="row.group_description" class="text-muted-foreground">{{ row.group_description }}</p>
    <p v-if="busy" role="status">处理中…</p>
    <p v-if="failure || result?.agent === 'unavailable'" role="alert">
      {{ failure || 'Agent 暂不可用，请检查模型连接。' }}
      <Button variant="outline" size="sm" :disabled="busy" @click="retry++">重试</Button>
    </p>
    <div v-if="result" class="flex flex-wrap items-center gap-2">
      <span>{{ result.reason }}</span>
      <Button v-if="candidate" size="sm" :disabled="busy" @click="accept(candidate)">
        {{ result.suggestion ? '采纳建议' : '确认标签' }} · {{ candidate.name }}
      </Button>
    </div>
    <details v-if="choices.length && !row.tag_keys.length">
      <summary class="cursor-pointer text-muted-foreground">手动选择</summary>
      <div class="mt-2 flex flex-wrap gap-2">
        <Button v-for="tag in choices" :key="tag.key" size="sm" variant="outline" :disabled="busy || !version" @click="accept(tag)">{{ tag.name }}</Button>
      </div>
    </details>
  </div>
</template>
