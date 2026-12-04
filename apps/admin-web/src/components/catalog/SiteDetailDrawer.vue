<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import {
  ArrowLeft,
  Eye,
  FlaskConical,
  LoaderCircle,
  PackageCheck,
  PackageX,
  Plus,
  SquarePen,
  TriangleAlert,
  X,
} from '@lucide/vue'
import type { GroupInfo, MetadataKind, TagItem } from '@/api/catalog'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type {
  ClassificationFailure,
  DetailRefreshState,
  DetailState,
} from '@/composables/useCatalog'
import { describeCatalogError, isRetryable } from '@/lib/catalog-error'
import {
  authorizationStatus,
  collectionStatus,
  formatRawValue,
  formatTimestamp,
  listingCounts,
} from '@/lib/catalog-format'
import ClassificationEditor from './ClassificationEditor.vue'
import GroupClassificationSummary from './GroupClassificationSummary.vue'
import SourceLink from './SourceLink.vue'
import StatusBadge from './StatusBadge.vue'
import FavoriteButton from './FavoriteButton.vue'
import GroupAnalysisPanel from './GroupAnalysisPanel.vue'
import GroupLinesPanel from './GroupLinesPanel.vue'
import GroupTaxonomyPreview from './GroupTaxonomyPreview.vue'
import SiteIcon from './SiteIcon.vue'
import LowRatePanel from './LowRatePanel.vue'
import SourcesPanel from './SourcesPanel.vue'
import type { ModelLine } from '@/api/catalog'
import type { FavoriteStatus } from '@/composables/useFavorites'
import { useGroupAnalysis } from '@/composables/useGroupAnalysis'
import { useGroupIntake, type GateSite } from '@/composables/useGroupIntake'
import { useTaxonomyPreview, type PreviewExpectation } from '@/composables/useTaxonomyPreview'
import type { useSources } from '@/composables/useSources'

const props = defineProps<{
  state: DetailState
  tags: TagItem[]
  categories: string[]
  saving?: boolean
  canReturnToSite?: boolean
  lastSavedGroupId?: string | null
  refresh?: DetailRefreshState
  classificationFailure?: ClassificationFailure | null
  /** 个人收藏状态；不传时不显示收藏按钮。 */
  favoriteStatus?: (siteId: string) => FavoriteStatus
  favoritePending?: ReadonlySet<string>
  /** 来源状态；不传时不显示来源与回执面板。 */
  sources?: ReturnType<typeof useSources>
  /** 分类政策版本，显式分析要带上；未读到时为 null。 */
  policyVersion?: number | null
  /** 只有服务端确认的管理员才看到分类写入口与只读预览；只读摘要始终可见。 */
  canWriteTaxonomy?: boolean
  /** 只有服务端确认当前管理员时显示展示资料编辑入口；写权限仍由服务端裁决。 */
  canEditMetadata?: boolean
}>()

const emit = defineEmits<{
  close: []
  'show-model': [key: string]
  'back-to-site': []
  'save-classification': [
    payload: {
      groupId: string
      categoryKey: string | null
      tagKeys: string[]
      expectedVersion: number
    },
  ]
  'reload-detail': [id: string]
  'dismiss-failure': []
  retry: [id: string]
  'favorite-add': [id: string]
  'favorite-remove': [id: string]
  'manual-intake': [line: ModelLine]
  /** 结构化导入成功：目录需要重新读取当前站点与列表。 */
  imported: []
  /** 打开展示资料编辑：只改名称（站点另可改图标），不改入口、授权或上架。 */
  'edit-metadata': [target: { kind: MetadataKind; id: string; name: string }]
  /** 打开手动新增：分组挂在当前站点下，线路挂在所选分组下；只给管理员。 */
  'add-manual': [target: { kind: 'group' | 'line'; parentId: string; parentName: string }]
}>()

const editing = ref<string | null>(null)

// 本组多选试测与显式分析的状态只对当前站点有效，换站点或关闭后清空。
const intake = useGroupIntake()
const analysis = useGroupAnalysis()
const analysisOpen = ref<string | null>(null)

// 预览绑定当前详情：响应提交前以最新的站点、分组与版本复核。
// 详情暂不可判定时返回 null，不据此作废在途请求。
function currentPreviewBinding(expected: PreviewExpectation): PreviewExpectation | null {
  const state = props.state
  if (state.phase !== 'ready') return null
  const group = state.detail.groups.find((entry) => entry.id === expected.groupId)
  return {
    siteId: state.detail.site.id,
    groupId: expected.groupId,
    groupVersion: group?.version ?? 0,
    policyVersion: props.policyVersion ?? 0,
  }
}

const preview = useTaxonomyPreview({ current: currentPreviewBinding })

watch(
  () => (props.state.phase === 'closed' ? null : props.state.id),
  () => {
    intake.reset()
    analysis.reset()
    analysisOpen.value = null
    preview.close()
  },
)

// 角色丢失时收起所有分类写入口与预览；迟到响应不能使它们重开。
watch(
  () => props.canWriteTaxonomy,
  (can) => {
    if (can) return
    editing.value = null
    analysisOpen.value = null
    preview.close()
  },
)

// 政策版本变化会使已显示的预览过期，直接收起，避免展示旧模板。
watch(
  () => props.policyVersion,
  () => preview.close(),
)

// 同一站点刷新后，预览仍须绑定当前分组与当前分组版本；版本变化或分组移除时收起。
// 同版本的同范围刷新不清掉已显示内容，也不触发新请求。
watch(
  () => {
    const state = props.state
    if (state.phase !== 'ready') return null
    const versions = state.detail.groups.map((group) => `${group.id}:${group.version ?? 0}`).join(',')
    return `${state.detail.site.id}|${versions}|${props.policyVersion ?? 0}`
  },
  () => {
    const expected = preview.state.value.expected
    if (!expected || props.state.phase !== 'ready') return
    const group = props.state.detail.groups.find((entry) => entry.id === expected.groupId)
    if (
      props.state.detail.site.id !== expected.siteId ||
      !group ||
      (group.version ?? 0) !== expected.groupVersion ||
      (props.policyVersion ?? 0) !== expected.policyVersion
    ) {
      preview.close()
    }
  },
)

const gate = computed<GateSite>(() => ({
  collection_state: site.value?.collection_state ?? 'uncollected',
  authorization_state: site.value?.authorization_state ?? 'unconfigured',
}))

const tagLabels = computed<Record<string, string>>(() =>
  Object.fromEntries(props.tags.map((tag) => [tag.key, tag.name])),
)

function attemptFor(groupId: string) {
  const current = analysis.attempt.value
  return current && current.groupId === groupId ? current : null
}

function runAnalysis(group: GroupInfo, fresh: boolean) {
  if (!props.canWriteTaxonomy) return
  const version = group.version ?? 0
  const policy = props.policyVersion ?? 0
  void (fresh ? analysis.startNew(group.id, version, policy) : analysis.run(group.id, version, policy))
}

/** 只读预览：点击才发同源 GET，不调用分析或任何写命令。 */
function togglePreview(group: GroupInfo) {
  if (!props.canWriteTaxonomy) return
  preview.toggle({
    siteId: site.value?.id ?? '',
    groupId: group.id,
    groupVersion: group.version ?? 0,
    policyVersion: props.policyVersion ?? 0,
  })
}

watch(
  () => (props.state.phase === 'closed' ? null : props.state.id),
  () => {
    editing.value = null
  },
)

// 关闭或切换编辑器时清掉上一次的失败说明，下次打开不会带着旧冲突。
watch(editing, () => emit('dismiss-failure'))

watch(
  () => props.lastSavedGroupId,
  (groupId) => {
    if (groupId && editing.value === groupId) editing.value = null
  },
)

const ready = computed(() => (props.state.phase === 'ready' ? props.state.detail : null))
const site = computed(() => ready.value?.site ?? null)
const groups = computed<GroupInfo[]>(() => ready.value?.groups ?? [])
const siteSources = computed(() => ready.value?.sources ?? [])
const rawEntries = computed(() => (site.value ? Object.entries(site.value) : []))
const listing = computed(() =>
  listingCounts(groups.value.flatMap((group) => group.lines)),
)
const title = computed(() => site.value?.name ?? '站点详情')

// 低倍率对比的数据：本站点所有分组的线路，附上所属分组名。
const rateLines = computed(() =>
  groups.value.flatMap((group) => group.lines.map((line) => ({ ...line, group_name: group.name }))),
)

function toggleEditor(groupId: string) {
  if (!props.canWriteTaxonomy) return
  editing.value = editing.value === groupId ? null : groupId
}

function onSave(
  groupId: string,
  payload: { categoryKey: string | null; tagKeys: string[]; expectedVersion: number },
) {
  emit('save-classification', { groupId, ...payload })
}

function onReload() {
  if (props.state.phase === 'ready') emit('reload-detail', props.state.id)
}

function failureFor(groupId: string): unknown {
  const failure = props.classificationFailure
  return failure && failure.groupId === groupId ? failure.error : null
}

const refreshing = computed(() => props.refresh?.phase === 'loading')
const refreshError = computed(() =>
  props.refresh?.phase === 'error' ? props.refresh.error : null,
)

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
        <div class="flex min-w-0 items-start gap-3">
          <SiteIcon v-if="site" :site-id="site.id" :name="site.name" />
          <div class="min-w-0">
            <DialogTitle class="break-words">{{ title }}</DialogTitle>
            <DialogDescription v-if="site" class="break-all">{{ site.entry_url }}</DialogDescription>
            <DialogDescription v-else>读取站点、分组、来源与模型线路</DialogDescription>
            <FavoriteButton
              v-if="site && favoriteStatus"
              class="mt-1 -ml-3"
              :site-name="site.name"
              :status="favoriteStatus(site.id)"
              :pending="favoritePending?.has(site.id)"
              @add="emit('favorite-add', site.id)"
              @remove="emit('favorite-remove', site.id)"
            />
            <div v-if="site && canEditMetadata" class="mt-2">
              <Button
                variant="outline"
                size="sm"
                :aria-label="`编辑站点资料：${site.name}`"
                @click="emit('edit-metadata', { kind: 'site', id: site.id, name: site.name })"
              >
                <SquarePen aria-hidden="true" />
                编辑站点资料
              </Button>
            </div>
          </div>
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
            <ul v-if="siteSources.length" class="mt-2 space-y-2">
              <li
                v-for="(source, index) in siteSources"
                :key="`${source.url}-${index}`"
                class="rounded-md border bg-background p-3"
              >
                <SourceLink :name="source.name" :url="source.url" />
                <p class="mt-1 text-xs text-muted-foreground">
                  采集于 {{ formatTimestamp(source.captured_at) }}
                </p>
              </li>
            </ul>
            <p v-else class="mt-2 text-sm text-muted-foreground">没有记录来源。</p>
          </section>

          <SourcesPanel
            v-if="sources"
            :site-id="site.id"
            :sources="sources"
            @imported="emit('imported')"
          />

          <LowRatePanel :lines="rateLines" />

          <section aria-labelledby="groups-title">
            <div class="flex flex-wrap items-baseline justify-between gap-2">
              <h3 id="groups-title" class="text-sm font-semibold text-foreground">
                分组（{{ groups.length }}）
              </h3>
              <span class="text-xs text-muted-foreground">原站名称与描述保持原样</span>
            </div>
            <div v-if="canEditMetadata" class="mt-2">
              <Button
                variant="outline"
                size="sm"
                :aria-label="`在站点下新增分组：${site.name}`"
                @click="emit('add-manual', { kind: 'group', parentId: site.id, parentName: site.name })"
              >
                <Plus aria-hidden="true" />
                新增分组
              </Button>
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

                <GroupClassificationSummary :group="group" :tags="tags" />

                <div v-if="canWriteTaxonomy" class="mt-3">
                  <Button
                    variant="outline"
                    size="sm"
                    :aria-expanded="preview.state.value.groupId === group.id && preview.state.value.phase !== 'idle'"
                    :aria-label="`预览分类变量：${group.name}`"
                    @click="togglePreview(group)"
                  >
                    <Eye aria-hidden="true" />
                    预览分类变量
                  </Button>
                  <GroupTaxonomyPreview
                    v-if="preview.state.value.groupId === group.id && preview.state.value.phase !== 'idle'"
                    :state="preview.state.value"
                  />
                </div>

                <div class="mt-3 flex flex-wrap gap-2">
                  <Button v-if="canWriteTaxonomy" variant="outline" size="sm" @click="toggleEditor(group.id)">
                    <SquarePen aria-hidden="true" />
                    {{ editing === group.id ? '收起分类编辑' : '确认 / 修订分类' }}
                  </Button>
                  <Button
                    v-if="canEditMetadata"
                    variant="outline"
                    size="sm"
                    :aria-label="`编辑分组资料：${group.name}`"
                    @click="
                      emit('edit-metadata', { kind: 'group', id: group.id, name: group.name })
                    "
                  >
                    <SquarePen aria-hidden="true" />
                    编辑分组资料
                  </Button>
                  <Button
                    v-if="canEditMetadata"
                    variant="outline"
                    size="sm"
                    :aria-label="`在分组下新增模型线路：${group.name}`"
                    @click="emit('add-manual', { kind: 'line', parentId: group.id, parentName: group.name })"
                  >
                    <Plus aria-hidden="true" />
                    新增模型线路
                  </Button>
                </div>

                <ClassificationEditor
                  v-if="editing === group.id && canWriteTaxonomy"
                  :group="group"
                  :categories="categories"
                  :tags="tags"
                  :saving="saving"
                  :error="failureFor(group.id)"
                  :refreshing="refreshing"
                  :refresh-error="refreshError"
                  @save="(payload) => onSave(group.id, payload)"
                  @cancel="editing = null"
                  @reload="onReload"
                />

                <GroupLinesPanel
                  :lines="group.lines"
                  :site="gate"
                  :intake="intake"
                  :can-edit-metadata="canEditMetadata"
                  @manual-intake="emit('manual-intake', $event)"
                  @show-model="emit('show-model', $event)"
                  @edit-metadata="
                    (line) => emit('edit-metadata', { kind: 'line', id: line.id, name: line.model_name })
                  "
                />

                <div v-if="canWriteTaxonomy" class="mt-3">
                  <Button
                    variant="outline"
                    size="sm"
                    :aria-expanded="analysisOpen === group.id"
                    @click="analysisOpen = analysisOpen === group.id ? null : group.id"
                  >
                    <FlaskConical aria-hidden="true" />
                    {{ analysisOpen === group.id ? '收起分类分析' : '分类分析（离线夹具）' }}
                  </Button>
                  <GroupAnalysisPanel
                    v-if="analysisOpen === group.id"
                    class="mt-3"
                    :attempt="attemptFor(group.id)"
                    :policy-version="policyVersion ?? null"
                    :labels="tagLabels"
                    @analyze="runAnalysis(group, false)"
                    @analyze-new="runAnalysis(group, true)"
                    @reload="onReload"
                  />
                </div>
              </li>
            </ul>
            <p v-else class="mt-2 text-sm text-muted-foreground">这个站点还没有分组记录。</p>
          </section>

          <p class="text-xs text-muted-foreground">
            本组线路可逐条加入试测，通过后只进入待管理员确认；下游同步不在这里进行。
          </p>
        </template>
      </div>
    </DialogContent>
  </Dialog>
</template>
