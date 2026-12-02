<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import {
  ArrowLeft,
  ExternalLink,
  LoaderCircle,
  PackageCheck,
  PackageX,
  SquarePen,
  TriangleAlert,
  X,
} from '@lucide/vue'
import type { GroupInfo, TagItem } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { DetailState } from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import {
  authorizationStatus,
  classificationDiff,
  collectionStatus,
  formatRawValue,
  formatTimestamp,
  listingCounts,
  listingStatus,
  quoteStatus,
} from '@/lib/catalog-format'
import ClassificationEditor from './ClassificationEditor.vue'
import QuoteDisplay from './QuoteDisplay.vue'
import StatusBadge from './StatusBadge.vue'

const props = defineProps<{
  state: DetailState
  tags: TagItem[]
  categories: string[]
  saving?: boolean
  canReturnToSite?: boolean
  lastSavedGroupId?: string | null
}>()

const emit = defineEmits<{
  close: []
  'show-model': [key: string]
  'back-to-site': []
  'save-classification': [payload: { groupId: string; categoryKey: string; tagKeys: string[] }]
  retry: [id: string]
}>()

const editing = ref<string | null>(null)

watch(
  () => (props.state.phase === 'closed' ? null : props.state.id),
  () => {
    editing.value = null
  },
)

watch(
  () => props.lastSavedGroupId,
  (groupId) => {
    if (groupId && editing.value === groupId) editing.value = null
  },
)

const ready = computed(() => (props.state.phase === 'ready' ? props.state.detail : null))
const site = computed(() => ready.value?.site ?? null)
const groups = computed<GroupInfo[]>(() => ready.value?.groups ?? [])
const sources = computed(() => ready.value?.sources ?? [])
const rawEntries = computed(() => (site.value ? Object.entries(site.value) : []))
const listing = computed(() =>
  listingCounts(groups.value.flatMap((group) => group.lines)),
)
const title = computed(() => site.value?.name ?? '站点详情')

const tagNames = computed(() => new Map(props.tags.map((tag) => [tag.key, tag.name])))

function tagLabel(key: string): string {
  return tagNames.value.get(key) ?? key
}

function namesFor(keys: readonly string[]): string {
  return keys.map((key) => tagLabel(key)).join('、')
}

function diffOf(group: GroupInfo) {
  return classificationDiff(group.confirmed_tag_keys, group.suggested_tag_keys)
}

function toggleEditor(groupId: string) {
  editing.value = editing.value === groupId ? null : groupId
}

function onSave(groupId: string, payload: { categoryKey: string; tagKeys: string[] }) {
  emit('save-classification', { groupId, ...payload })
}

function onOpenChange(open: boolean) {
  if (!open) emit('close')
}

function errorCopy() {
  return describeCatalogError(props.state.phase === 'error' ? props.state.error : null)
}
</script>

<template>
  <Dialog :open="state.phase !== 'closed'" @update:open="onOpenChange">
    <DialogContent side="right">
      <header class="flex items-start justify-between gap-4 border-b p-4">
        <div class="min-w-0">
          <DialogTitle class="break-words">{{ title }}</DialogTitle>
          <DialogDescription v-if="site" class="break-all">{{ site.entry_url }}</DialogDescription>
          <DialogDescription v-else>读取站点、分组、来源与模型线路</DialogDescription>
        </div>
        <DialogClose as-child>
          <Button variant="ghost" size="sm">
            <X aria-hidden="true" />
            <span class="sr-only">关闭站点详情</span>
          </Button>
        </DialogClose>
      </header>

      <div class="min-h-0 flex-1 space-y-6 overflow-y-auto p-4">
        <div
          v-if="state.phase === 'loading'"
          role="status"
          class="flex items-center gap-2 text-sm text-muted-foreground"
        >
          <LoaderCircle class="size-4 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          正在读取站点详情…
        </div>

        <Alert v-else-if="state.phase === 'error'" variant="destructive">
          <TriangleAlert class="mt-0.5 size-5 shrink-0 text-danger" aria-hidden="true" />
          <div class="grid gap-1">
            <AlertTitle>{{ errorCopy().title }}</AlertTitle>
            <AlertDescription>{{ errorCopy().detail }}</AlertDescription>
            <div v-if="isRetryable(state.error)">
              <Button variant="outline" size="sm" class="mt-2" @click="emit('retry', state.id)">
                重试
              </Button>
            </div>
          </div>
        </Alert>

        <template v-else-if="site">
          <div class="flex flex-wrap items-center gap-2">
            <StatusBadge :tone="collectionStatus(site.collection_state).tone">
              {{ collectionStatus(site.collection_state).text }}
            </StatusBadge>
            <StatusBadge :tone="authorizationStatus(site.authorization_state).tone">
              {{ authorizationStatus(site.authorization_state).text }}
            </StatusBadge>
            <StatusBadge :tone="listing.listed > 0 ? 'success' : 'neutral'">
              <PackageCheck v-if="listing.listed > 0" aria-hidden="true" />
              <PackageX v-else aria-hidden="true" />
              已上架 {{ listing.listed }}/{{ listing.total }} 条线路
            </StatusBadge>
          </div>
          <p class="-mt-3 text-xs text-muted-foreground">
            收录、授权与上架互不推断：收录不授权，授权也不代表线路已上架。
          </p>

          <div v-if="canReturnToSite">
            <Button variant="outline" size="sm" @click="emit('back-to-site')">
              <ArrowLeft aria-hidden="true" />
              返回站点
            </Button>
          </div>

          <section aria-labelledby="raw-fields-title">
            <h3 id="raw-fields-title" class="text-sm font-semibold text-foreground">原始字段</h3>
            <p class="mt-0.5 text-xs text-muted-foreground">
              按后端返回原样展示；空值显示“未提供”，不当作 0。
            </p>
            <dl
              class="mt-2 grid grid-cols-[minmax(0,10rem)_minmax(0,1fr)] gap-x-4 gap-y-2 rounded-md border bg-background p-3 text-sm"
            >
              <template v-for="[key, value] in rawEntries" :key="key">
                <dt class="font-mono text-xs break-all text-muted-foreground">{{ key }}</dt>
                <dd class="break-words">{{ formatRawValue(value) }}</dd>
              </template>
            </dl>
          </section>

          <section aria-labelledby="sources-title">
            <h3 id="sources-title" class="text-sm font-semibold text-foreground">来源</h3>
            <ul v-if="sources.length" class="mt-2 space-y-2">
              <li
                v-for="(source, index) in sources"
                :key="`${source.url}-${index}`"
                class="rounded-md border bg-background p-3"
              >
                <a
                  :href="source.url"
                  target="_blank"
                  rel="noopener noreferrer"
                  class="inline-flex items-center gap-1.5 text-sm font-medium text-foreground underline underline-offset-4"
                >
                  {{ source.name }}
                  <ExternalLink class="size-3.5" aria-hidden="true" />
                  <span class="sr-only">（在新窗口打开）</span>
                </a>
                <p class="mt-1 text-xs text-muted-foreground">
                  采集于 {{ formatTimestamp(source.captured_at) }}
                </p>
              </li>
            </ul>
            <p v-else class="mt-2 text-sm text-muted-foreground">没有记录来源。</p>
          </section>

          <section aria-labelledby="groups-title">
            <div class="flex flex-wrap items-baseline justify-between gap-2">
              <h3 id="groups-title" class="text-sm font-semibold text-foreground">
                分组（{{ groups.length }}）
              </h3>
              <span class="text-xs text-muted-foreground">原站名称与描述保持原样</span>
            </div>

            <ul v-if="groups.length" class="mt-2 space-y-3">
              <li v-for="group in groups" :key="group.id" class="rounded-lg border bg-background p-3">
                <div class="flex flex-wrap items-start justify-between gap-2">
                  <div class="min-w-0">
                    <p class="font-medium break-words text-foreground">{{ group.name }}</p>
                    <p
                      v-if="group.description"
                      class="mt-0.5 text-sm break-words whitespace-pre-line text-muted-foreground"
                    >
                      {{ group.description }}
                    </p>
                    <p v-else class="mt-0.5 text-xs text-muted-foreground">
                      原站没有提供分组描述。
                    </p>
                  </div>
                  <StatusBadge :tone="group.category_key ? 'neutral' : 'warning'">
                    <code v-if="group.category_key" class="text-xs">{{ group.category_key }}</code>
                    <span v-else>待判断</span>
                  </StatusBadge>
                </div>

                <div class="mt-3 grid gap-3 sm:grid-cols-2">
                  <div>
                    <p class="text-xs font-medium text-muted-foreground">已确认</p>
                    <div v-if="group.confirmed_tag_keys.length" class="mt-1 flex flex-wrap gap-1">
                      <span
                        v-for="key in group.confirmed_tag_keys"
                        :key="key"
                        class="rounded border border-border bg-muted px-1.5 py-0.5 text-xs"
                      >
                        {{ tagLabel(key) }}
                      </span>
                    </div>
                    <p v-else class="mt-1 text-xs text-muted-foreground">尚未确认分类或标签</p>
                    <p v-if="group.category_key" class="mt-1 text-xs text-muted-foreground">
                      分类：<code>{{ group.category_key }}</code>
                    </p>
                  </div>
                  <div>
                    <p class="text-xs font-medium text-muted-foreground">建议</p>
                    <div v-if="group.suggested_tag_keys.length" class="mt-1 flex flex-wrap gap-1">
                      <span
                        v-for="key in group.suggested_tag_keys"
                        :key="key"
                        class="rounded border border-dashed border-border bg-card px-1.5 py-0.5 text-xs"
                      >
                        {{ tagLabel(key) }}
                      </span>
                    </div>
                    <p v-else class="mt-1 text-xs text-muted-foreground">暂无建议</p>
                    <p v-if="diffOf(group).differs" class="mt-1 text-xs text-warning">
                      建议与确认不同：
                      <template v-if="diffOf(group).suggestedOnly.length">
                        建议新增 {{ namesFor(diffOf(group).suggestedOnly) }}
                      </template>
                      <template v-if="diffOf(group).suggestedOnly.length && diffOf(group).confirmedOnly.length">
                        ；
                      </template>
                      <template v-if="diffOf(group).confirmedOnly.length">
                        确认独有 {{ namesFor(diffOf(group).confirmedOnly) }}
                      </template>
                    </p>
                  </div>
                </div>

                <Button variant="outline" size="sm" class="mt-3" @click="toggleEditor(group.id)">
                  <SquarePen aria-hidden="true" />
                  {{ editing === group.id ? '收起分类编辑' : '确认 / 修订分类' }}
                </Button>

                <ClassificationEditor
                  v-if="editing === group.id"
                  :group="group"
                  :categories="categories"
                  :tags="tags"
                  :saving="saving"
                  @save="(payload) => onSave(group.id, payload)"
                  @cancel="editing = null"
                />

                <div class="mt-3">
                  <p class="text-xs font-medium text-muted-foreground">
                    模型线路（{{ group.lines.length }}）
                  </p>
                  <ul v-if="group.lines.length" class="mt-1 space-y-2">
                    <li
                      v-for="line in group.lines"
                      :key="line.id"
                      class="flex flex-wrap items-start justify-between gap-2 rounded-md border bg-card p-2"
                    >
                      <div class="min-w-0">
                        <p class="text-sm font-medium break-words text-foreground">
                          {{ line.model_name }}
                        </p>
                        <p class="font-mono text-xs break-all text-muted-foreground">
                          {{ line.model_key }}
                        </p>
                        <div class="mt-1 flex flex-wrap gap-1">
                          <StatusBadge
                            :tone="listingStatus(line.listed).tone"
                            :icon="line.listed ? PackageCheck : PackageX"
                          >
                            {{ listingStatus(line.listed).text }}
                          </StatusBadge>
                          <StatusBadge :tone="quoteStatus(line.quote.state).tone">
                            {{ quoteStatus(line.quote.state).text }}
                          </StatusBadge>
                        </div>
                      </div>
                      <div class="flex flex-col items-end gap-1">
                        <QuoteDisplay :quote="line.quote" compact />
                        <button
                          type="button"
                          class="text-xs text-foreground underline underline-offset-4"
                          @click="emit('show-model', line.model_key)"
                        >
                          查看该模型的全部线路
                        </button>
                      </div>
                    </li>
                  </ul>
                  <p v-else class="mt-1 text-sm text-muted-foreground">
                    该分组还没有记录模型线路。
                  </p>
                </div>
              </li>
            </ul>
            <p v-else class="mt-2 text-sm text-muted-foreground">这个站点还没有分组记录。</p>
          </section>

          <p class="text-xs text-muted-foreground">
            目录只读展示目录与分类；试测、入库和下游同步不在这里进行。
          </p>
        </template>
      </div>
    </DialogContent>
  </Dialog>
</template>
