<script setup lang="ts">
import { computed, ref } from 'vue'
import { Database, Globe, KeyRound, ListChecks, Plus, ShieldCheck, Tags, TriangleAlert, X } from '@lucide/vue'
import type { CreateSiteInput, CreateTagInput, LineItem } from '@/api/catalog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import ManualIntakeDialog from '@/components/intake/ManualIntakeDialog.vue'
import { useCatalog, type CatalogTab } from '@/composables/useCatalog'
import { describeCatalogError } from '@/lib/catalog-error'
import AddSiteDialog from './AddSiteDialog.vue'
import CatalogFilters from './CatalogFilters.vue'
import CatalogPagination from './CatalogPagination.vue'
import ModelLinesTable from './ModelLinesTable.vue'
import SiteDetailDrawer from './SiteDetailDrawer.vue'
import SiteList from './SiteList.vue'
import TagManagerDialog from './TagManagerDialog.vue'

const {
  view,
  token,
  hasToken,
  lines,
  sites,
  tags,
  detail,
  notice,
  mutating,
  collectingId,
  lastSavedGroupId,
  detailRefresh,
  classificationFailure,
  canReturnToSite,
  categories,
  activeTags,
  hasFilters,
  setToken,
  clearToken,
  setTab,
  submitSearch,
  setCategory,
  toggleTag,
  clearFilters,
  clearModelFilter,
  focusModel,
  setPage,
  openSite,
  closeDetail,
  showModel,
  backToSite,
  collectSite,
  addSite,
  createTag,
  saveClassification,
  refreshDetail,
  dismissClassificationFailure,
  reload,
  retryTags,
  dismissNotice,
} = useCatalog()

const tokenDraft = ref('')
const editingToken = ref(false)
const addOpen = ref(false)
const tagOpen = ref(false)
const addError = ref<string | null>(null)
const tagError = ref<string | null>(null)
/** 手动加入试测的目标线路；为 null 时对话框关闭。 */
const manualLine = ref<LineItem | null>(null)
/**
 * 手动试测的倍率上限：取该线路当前的折算倍率。
 * 只有可比且有有效数值的报价才给上限；缺项保留 null，由对话框提示管理员补齐，不补 0。
 */
const manualMaxMultiplier = computed(() => {
  const quote = manualLine.value?.quote
  if (!quote || quote.state !== 'comparable') return null
  const value = quote.effective_multiplier?.trim()
  return value && /^\d+(?:\.\d+)?$/.test(value) ? value : null
})

function applyToken() {
  const value = tokenDraft.value.trim()
  if (!value) return
  setToken(value)
  tokenDraft.value = ''
  editingToken.value = false
}

function onTab(value: string | number) {
  if (typeof value === 'string') setTab(value as CatalogTab)
}

async function submitAddSite(input: CreateSiteInput) {
  addError.value = null
  const result = await addSite(input)
  if (result.ok) {
    addOpen.value = false
    return
  }
  addError.value = describeCatalogError(result.error).detail
}

async function submitTag(input: CreateTagInput) {
  tagError.value = null
  const result = await createTag(input)
  if (result.ok) {
    tagOpen.value = false
    return
  }
  tagError.value = describeCatalogError(result.error).detail
}

async function onSaveClassification(payload: {
  groupId: string
  categoryKey: string | null
  tagKeys: string[]
  expectedVersion: number
}) {
  await saveClassification(payload.groupId, {
    category_key: payload.categoryKey,
    tag_keys: payload.tagKeys,
    expected_version: payload.expectedVersion,
  })
}
</script>

<template>
  <section aria-labelledby="catalog-title" class="space-y-5">
    <div class="flex flex-wrap items-start justify-between gap-4">
      <div class="min-w-0">
        <h2 id="catalog-title" class="text-lg font-semibold">目录</h2>
        <p class="mt-1 max-w-2xl text-sm text-muted-foreground">
          收录、授权与上架各自独立。倍率按充值折算后展示，标称倍率与计费口径其次；缺项显示待核对，不参与最低价比较。
        </p>
      </div>
      <div class="flex flex-wrap gap-2">
        <Button variant="outline" @click="tagOpen = true">
          <Tags aria-hidden="true" />
          稳定标签
        </Button>
        <Button @click="addOpen = true">
          <Plus aria-hidden="true" />
          添加站点
        </Button>
      </div>
    </div>

    <section aria-labelledby="catalog-token-title" class="rounded-lg border bg-card p-4">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="min-w-0">
          <h3 id="catalog-token-title" class="text-sm font-semibold">管理员访问令牌</h3>
          <p class="mt-0.5 text-xs text-muted-foreground">
            只保存在本页内存，同源以 Bearer 头发送；刷新后清空，不写入存储、不回显、不进日志。
          </p>
        </div>
        <Badge v-if="hasToken" variant="success">
          <ShieldCheck aria-hidden="true" />
          已载入
        </Badge>
        <Badge v-else variant="warning">
          <KeyRound aria-hidden="true" />
          未载入
        </Badge>
      </div>

      <form
        v-if="!hasToken || editingToken"
        class="mt-3 flex flex-wrap items-end gap-2"
        @submit.prevent="applyToken"
      >
        <div class="min-w-56 flex-1">
          <label for="catalog-token" class="sr-only">管理员访问令牌</label>
          <Input
            id="catalog-token"
            v-model="tokenDraft"
            type="password"
            autocomplete="off"
            spellcheck="false"
            placeholder="输入当前部署配置的管理员访问令牌"
          />
        </div>
        <Button type="submit" :disabled="!tokenDraft.trim()">载入令牌</Button>
        <Button v-if="hasToken" type="button" variant="ghost" @click="editingToken = false">
          取消
        </Button>
      </form>
      <div v-else class="mt-3 flex flex-wrap gap-2">
        <Button variant="outline" size="sm" @click="editingToken = true">更换令牌</Button>
        <Button variant="ghost" size="sm" @click="clearToken()">清除令牌</Button>
      </div>
    </section>

    <Alert v-if="notice" :variant="notice.tone === 'error' ? 'destructive' : 'default'">
      <TriangleAlert
        v-if="notice.tone === 'error'"
        class="mt-0.5 size-5 shrink-0 text-danger"
        aria-hidden="true"
      />
      <ShieldCheck v-else class="mt-0.5 size-5 shrink-0 text-success" aria-hidden="true" />
      <div class="flex min-w-0 flex-1 items-start justify-between gap-2">
        <AlertDescription>{{ notice.text }}</AlertDescription>
        <Button variant="ghost" size="sm" aria-label="关闭提示" @click="dismissNotice()">
          <X aria-hidden="true" />
        </Button>
      </div>
    </Alert>

    <Tabs :model-value="view.tab" @update:model-value="onTab">
      <TabsList aria-label="渠道目录视图">
        <TabsTrigger value="models">
          <ListChecks aria-hidden="true" />
          模型
        </TabsTrigger>
        <TabsTrigger value="collected">
          <Database aria-hidden="true" />
          已收录
        </TabsTrigger>
        <TabsTrigger value="uncollected">
          <Globe aria-hidden="true" />
          未收录
        </TabsTrigger>
      </TabsList>

      <div class="mt-4 space-y-4">
        <CatalogFilters
          :tab="view.tab"
          :q="view.q"
          :category-key="view.categoryKey"
          :tag-key="view.tagKey"
          :model-key="view.modelKey"
          :categories="categories"
          :tags="activeTags"
          :disabled="!hasToken"
          @search="submitSearch"
          @category="setCategory"
          @tag="toggleTag"
          @clear="clearFilters"
          @clear-model="clearModelFilter"
        />

        <TabsContent value="models" class="space-y-4">
          <ModelLinesTable
            :state="lines"
            :tags="tags.items"
            :has-filters="hasFilters"
            :busy="mutating"
            @open-site="openSite"
            @focus-model="focusModel"
            @manual-intake="manualLine = $event"
            @clear-filters="clearFilters"
            @retry="reload"
          />
          <CatalogPagination
            v-if="lines.phase === 'ready' && lines.items.length > 0"
            :page="lines.page"
            :limit="lines.limit"
            :total="lines.total"
            :count="lines.items.length"
            :disabled="mutating"
            @page="setPage"
          />
        </TabsContent>

        <TabsContent value="collected" class="space-y-4">
          <SiteList
            :state="sites"
            tab="collected"
            :has-filters="view.q !== ''"
            :busy="mutating"
            :collecting-id="collectingId"
            @open="openSite"
            @collect="collectSite"
            @add-site="addOpen = true"
            @clear-filters="clearFilters"
            @retry="reload"
          />
          <CatalogPagination
            v-if="sites.phase === 'ready' && sites.items.length > 0"
            :page="sites.page"
            :limit="sites.limit"
            :total="sites.total"
            :count="sites.items.length"
            :disabled="mutating"
            @page="setPage"
          />
        </TabsContent>

        <TabsContent value="uncollected" class="space-y-4">
          <SiteList
            :state="sites"
            tab="uncollected"
            :has-filters="view.q !== ''"
            :busy="mutating"
            :collecting-id="collectingId"
            @open="openSite"
            @collect="collectSite"
            @add-site="addOpen = true"
            @clear-filters="clearFilters"
            @retry="reload"
          />
          <CatalogPagination
            v-if="sites.phase === 'ready' && sites.items.length > 0"
            :page="sites.page"
            :limit="sites.limit"
            :total="sites.total"
            :count="sites.items.length"
            :disabled="mutating"
            @page="setPage"
          />
        </TabsContent>
      </div>
    </Tabs>

    <SiteDetailDrawer
      :state="detail"
      :tags="tags.items"
      :categories="categories"
      :saving="mutating"
      :can-return-to-site="canReturnToSite"
      :last-saved-group-id="lastSavedGroupId"
      :refresh="detailRefresh"
      :classification-failure="classificationFailure"
      @close="closeDetail"
      @show-model="showModel"
      @back-to-site="backToSite"
      @save-classification="onSaveClassification"
      @reload-detail="refreshDetail"
      @dismiss-failure="dismissClassificationFailure"
      @retry="openSite"
    />

    <AddSiteDialog
      v-model:open="addOpen"
      :submitting="mutating"
      :error-text="addError"
      @submit="submitAddSite"
    />

    <TagManagerDialog
      v-model:open="tagOpen"
      :state="tags"
      :submitting="mutating"
      :error-text="tagError"
      @create="submitTag"
      @retry="retryTags"
    />

    <!-- 目录模型行的试测入口：与入库规则共用同一后端资格检查。 -->
    <!-- 倍率上限取该线路当前的折算倍率；不参与比较的报价不给上限，由对话框要求管理员补齐。 -->
    <ManualIntakeDialog
      v-if="manualLine"
      :open="manualLine !== null"
      :token="token"
      :line-id="manualLine?.id ?? ''"
      :model-name="manualLine?.model_name ?? ''"
      :model-key="manualLine?.model_key ?? ''"
      :max-multiplier="manualMaxMultiplier"
      @update:open="!$event && (manualLine = null)"
    />
  </section>
</template>
