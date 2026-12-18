<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue'
import { Check, LoaderCircle, X } from '@lucide/vue'
import { CatalogApiError, type PageResult } from '@/api/catalog'
import {
  fetchIndexSettings, previewIndexSettings, saveIndexSettings,
  type IndexMatch, type IndexRules, type IndexSettings,
} from '@/api/catalog-index'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Textarea } from '@/components/ui/textarea'
import { describeCatalogError, isRetryable, isUnknownSaveResult } from '@/lib/catalog-error'
import { formatMultiplier } from '@/lib/catalog-format'
import CatalogPagination from './CatalogPagination.vue'

const props = defineProps<{ inspecting: boolean }>()
const emit = defineEmits<{ close: []; refresh: []; inspect: [siteId: string] }>()
const options = [
  { key: 'group', label: '分组名称' },
  { key: 'site', label: '站点或渠道名称' },
  { key: 'both', label: '两者都匹配' },
] as const
const field = ref<IndexRules['match_field']>('group')
const input = ref('')
const settings = shallowRef<IndexSettings>()
const loading = ref(false)
const saving = ref(false)
const saved = ref(false)
const reloaded = ref(false)
const error = shallowRef<CatalogApiError>()
const preview = shallowRef<PageResult<IndexMatch>>()
const previewError = shallowRef<CatalogApiError>()
const page = ref(1)
const retry = ref(0)
const session = new AbortController()
onBeforeUnmount(() => session.abort())

const rules = computed<IndexRules>(() => {
  const words = new Map<string, string>()
  for (const line of input.value.split(/\r?\n/)) {
    const word = line.trim()
    const key = word.replace(/[A-Z]/g, letter => letter.toLowerCase())
    if (word && !words.has(key)) words.set(key, word)
  }
  return { match_field: field.value, keywords: [...words.values()] }
})
const validation = computed(() => {
  if (rules.value.keywords.length > 100) return '最多可设置 100 个关键词。'
  if (rules.value.keywords.some(word => [...word].length > 100 || /\p{Cc}/u.test(word))) {
    return '每个关键词限 100 个字符，请移除制表符等控制字符。'
  }
  return ''
})
const changed = computed(() => settings.value && (
  settings.value.match_field !== field.value || settings.value.keywords.join('\n') !== rules.value.keywords.join('\n')
))
const readRequired = computed(() => settings.value && error.value &&
  (error.value.kind === 'conflict' || isUnknownSaveResult(error.value)))
const canSave = computed(() => changed.value && !loading.value && !saving.value && !validation.value &&
  !readRequired.value && (!error.value || isRetryable(error.value)) && (!rules.value.keywords.length || !!preview.value))

async function load() {
  if (loading.value || saving.value) return
  loading.value = true
  error.value = undefined
  saved.value = false
  try {
    const current = await fetchIndexSettings(session.signal)
    if (session.signal.aborted) return
    // 冲突或回执不明时，重读只更新对照版本，保留本次输入供管理员比较。
    reloaded.value = !!settings.value
    if (reloaded.value) {
      emit('refresh')
      retry.value++
    } else {
      field.value = current.match_field
      input.value = current.keywords.join('\n')
    }
    settings.value = current
    page.value = 1
  } catch (cause) {
    if (!session.signal.aborted) error.value = cause as CatalogApiError
  } finally {
    loading.value = false
  }
}
void load()

watch(rules, () => {
  page.value = 1
  if (changed.value) saved.value = false
  if (error.value?.kind === 'invalid') error.value = undefined
})

// 输入和翻页共用一个请求代次，旧草稿的计数和命中词不能覆盖新结果。
watch([rules, page, retry, () => !!settings.value], ([draft, currentPage], _, cleanup) => {
  preview.value = undefined
  previewError.value = undefined
  if (!settings.value || validation.value || !draft.keywords.length) return
  const controller = new AbortController()
  const timer = setTimeout(async () => {
    try {
      const result = await previewIndexSettings(draft, currentPage, controller.signal)
      if (controller.signal.aborted) return
      if (currentPage > 1 && !result.items.length) page.value = 1
      else preview.value = result
    } catch (cause) {
      if (!controller.signal.aborted) previewError.value = cause as CatalogApiError
    }
  }, 300)
  cleanup(() => {
    clearTimeout(timer)
    controller.abort()
  })
})

async function save() {
  if (!settings.value || !canSave.value) return
  saving.value = true
  error.value = undefined
  try {
    const result = await saveIndexSettings(settings.value.version, rules.value, session.signal)
    if (session.signal.aborted) return
    settings.value = result
    input.value = result.keywords.join('\n')
    reloaded.value = false
    saved.value = true
    emit('refresh')
  } catch (cause) {
    if (session.signal.aborted) return
    error.value = cause as CatalogApiError
    // 规则可能已经变更，立即按服务端实际值刷新，避免直接关闭时留下旧计数。
    if (readRequired.value) emit('refresh')
  } finally {
    saving.value = false
  }
}

function source(row: IndexMatch) {
  if (row.record_kind === 'public_reference') return '公开采集'
  if (row.source_instance) return `${row.source_instance} · 渠道 ${row.channel_id}`
  return row.record_kind === 'account_group' ? '账号分组' : '站点目录'
}
</script>

<template>
  <Dialog v-if="!props.inspecting" :open="true" @update:open="open => { if (!open && !saving) emit('close') }">
    <DialogContent class="max-h-[92dvh] w-[min(94vw,46rem)] overflow-hidden rounded-xl">
      <header class="flex shrink-0 items-start justify-between gap-3 border-b p-4 sm:px-6">
        <div class="space-y-1">
          <DialogTitle>索引设置</DialogTitle>
          <DialogDescription>全站共用，影响模型目录和站点分组排行。移除关键词并保存即可恢复索引。</DialogDescription>
        </div>
        <Button variant="ghost" size="sm" aria-label="关闭索引设置" :disabled="saving" @click="emit('close')"><X /></Button>
      </header>
      <div class="min-h-0 space-y-4 overflow-y-auto overscroll-contain p-4 text-sm sm:px-6">
        <p v-if="loading" role="status">正在读取索引设置…</p>
        <template v-else-if="settings">
          <div v-if="reloaded" role="status" class="space-y-1 rounded-lg bg-muted p-3 [overflow-wrap:anywhere]">
            <p class="font-medium">已重读全站设置，{{ changed ? '请核对下方草稿后再保存。' : '当前内容与全站设置一致。' }}</p>
            <p>{{ options.find(option => option.key === settings?.match_field)?.label }} · {{ settings.keywords.join('、') || '无排除关键词' }}</p>
          </div>
          <fieldset :disabled="saving" class="space-y-2">
            <legend class="font-medium">匹配范围</legend>
            <div class="flex flex-wrap gap-1 rounded-lg bg-muted p-1">
              <Button v-for="item in options" :key="item.key" class="grow" size="sm"
                :aria-pressed="field === item.key" :variant="field === item.key ? 'outline' : 'ghost'"
                @click="field = item.key">{{ item.label }}</Button>
            </div>
          </fieldset>
          <div class="space-y-2">
            <div class="flex items-center justify-between">
              <label for="catalog-excluded-words" class="font-medium">排除关键词</label>
              <span class="text-xs text-muted-foreground">{{ rules.keywords.length }} / 100 个</span>
            </div>
            <Textarea id="catalog-excluded-words" v-model="input" :disabled="saving" rows="4"
              class="min-h-24 resize-y font-sans text-sm" aria-describedby="index-word-hint"
              :placeholder="'测试\nsandbox'" />
            <p id="index-word-hint" class="text-xs text-muted-foreground">每行一个，名称包含任一词即排除，英文忽略大小写。</p>
            <p v-if="validation" role="alert" class="text-destructive">{{ validation }}</p>
          </div>
          <section v-if="!validation" class="space-y-2" aria-label="排除预览">
            <h3 class="flex items-center gap-2 font-medium">排除预览
              <span v-if="preview" class="text-primary" role="status">当前可见范围内命中 {{ preview.total }} 个分组</span>
            </h3>
            <p v-if="!rules.keywords.length" class="rounded-lg bg-muted p-3 text-muted-foreground">
              {{ settings.keywords.length ? '保存后将恢复所有被关键词排除的分组。' : '当前没有排除关键词。' }}
            </p>
            <div v-else-if="previewError" role="alert" class="flex items-center gap-2 text-destructive">
              预览失败，{{ describeCatalogError(previewError).title }}
              <Button v-if="isRetryable(previewError)" size="sm" variant="outline" @click="retry++">重试</Button>
            </div>
            <p v-else-if="!preview" role="status" class="text-muted-foreground">正在匹配可见分组…</p>
            <p v-else-if="!preview.total" class="rounded-lg bg-muted p-3 text-muted-foreground">当前可见分组中没有匹配项。</p>
            <template v-else>
              <ul class="divide-y rounded-lg border">
                <li v-for="row in preview.items" :key="row.row_id" class="space-y-1 p-3 [overflow-wrap:anywhere]">
                  <div class="flex flex-wrap items-center gap-2">
                    <strong class="font-medium">{{ row.group_name }}</strong>
                    <span v-if="row.raw_multiplier" class="text-xs tabular-nums text-muted-foreground">{{ formatMultiplier(row.raw_multiplier) }}</span>
                    <span v-for="word in row.matched_keywords" :key="word" class="rounded bg-warning-soft px-2 py-0.5 text-xs text-warning">命中「{{ word }}」</span>
                  </div>
                  <div class="flex flex-wrap items-center justify-between gap-x-3 text-xs text-muted-foreground">
                    <span class="min-w-0">{{ row.site_name || '未映射站点' }} · {{ source(row) }}
                      <template v-if="row.account_name"> · {{ row.account_name }}</template>
                      <template v-if="row.channel_name && row.channel_name !== row.account_name"> · {{ row.channel_name }}</template>
                      · 上游组 {{ row.upstream_key }}
                    </span>
                    <Button v-if="row.site_id" size="sm" variant="ghost" class="min-h-7 px-1 py-0 text-xs text-primary"
                      :disabled="saving" @click="emit('inspect', row.site_id)">核对来源</Button>
                  </div>
                </li>
              </ul>
              <CatalogPagination v-if="preview.total > preview.limit" :page="page" :limit="preview.limit"
                :total="preview.total" :count="preview.items.length" :disabled="saving" @page="page = $event" />
            </template>
          </section>
        </template>
      </div>
      <footer class="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t p-4 sm:px-6">
        <div v-if="error" role="alert" class="flex w-full items-center justify-between gap-2 text-sm text-destructive">
          <p v-if="readRequired">{{ error.kind === 'conflict' ? '全站规则已被修改' : '保存结果待确认' }}，请重新读取并核对，草稿会保留。</p>
          <p v-else>{{ describeCatalogError(error).detail }}</p>
          <Button v-if="isRetryable(error)" size="sm" variant="outline" @click="load">重新读取</Button>
        </div>
        <span v-if="saved" class="mr-auto flex items-center gap-1 text-sm text-success" role="status"><Check class="size-4" />已保存</span>
        <Button variant="outline" :disabled="saving" @click="emit('close')">{{ changed ? '取消' : '关闭' }}</Button>
        <Button :disabled="!canSave" @click="save"><LoaderCircle v-if="saving" class="animate-spin" />{{ saving ? '保存中…' : '保存设置' }}</Button>
      </footer>
    </DialogContent>
  </Dialog>
</template>
