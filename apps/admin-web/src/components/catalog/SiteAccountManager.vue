<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { fetchGroupCatalog, fetchSiteAccounts, createAccountGroup, createSiteAccount, confirmLegacyAccountOwnership, renameSiteAccount, type AccountItem, type GroupCatalogRow, type SiteAccounts } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import SiteApiConnectionPanel from './SiteApiConnectionPanel.vue'
import type { SiteConnectionApi } from '@/api/site-api-connection'
import { formatMultiplier, formatTimestamp } from '@/lib/catalog-format'

const props = defineProps<{ siteId: string; siteName: string; connectionApi?: SiteConnectionApi }>()
const emit = defineEmits<{ 'open-group': [target: { siteId: string; groupId: string }] }>()
const accounts = ref<SiteAccounts | null>(null)
const groupRows = ref<GroupCatalogRow[]>([])
const groupTotal = ref(0)
const groupPage = ref(1)
const groupLoading = ref(false)
const groupError = ref<string | null>(null)
const selectedId = ref('')
const loading = ref(false)
const saving = ref(false)
const error = ref<string | null>(null)
const editingName = ref('')
let controller: AbortController | null = null
let generation = 0
let groupController: AbortController | null = null
let groupGeneration = 0
const groupKey = ref('')
const groupName = ref('')
const legacyDialogOpen = ref(false)
const legacyTargetId = ref('')
const legacyConfirmed = ref(false)
const legacyError = ref<string | null>(null)

const selected = computed(() => accounts.value?.items.find((item) => item.id === selectedId.value) ?? null)

async function load(preferId?: string) {
  controller?.abort()
  const current = new AbortController()
  controller = current
  const seq = ++generation
  loading.value = true
  error.value = null
  try {
    const data = await fetchSiteAccounts(props.siteId, { signal: current.signal })
    if (seq !== generation) return
    accounts.value = data
    const preferred = preferId ?? selectedId.value
    const nextId = data.items.some((item) => item.id === preferred)
      ? preferred
      : data.items[0]?.id ?? ''
    const selectionChanged = selectedId.value !== nextId
    selectedId.value = nextId
    editingName.value = data.items.find((item) => item.id === nextId)?.display_name ?? ''
    if (!selectionChanged) await loadGroups()
  } catch {
    if (seq === generation) error.value = '读取账号列表失败，请重试。'
  } finally {
    if (seq === generation) loading.value = false
  }
}

async function loadGroups(page = groupPage.value) {
  groupController?.abort()
  const current = new AbortController()
  groupController = current
  const seq = ++groupGeneration
  groupPage.value = page
  groupError.value = null
  const account = selected.value
  if (!account) {
    groupRows.value = []
    groupTotal.value = 0
    groupLoading.value = false
    return
  }
  groupLoading.value = true
  try {
    const result = await fetchGroupCatalog({ scope: 'all', site_id: props.siteId, account_id: account.id, page, limit: 25 }, { signal: current.signal })
    if (seq !== groupGeneration || selectedId.value !== account.id) return
    groupRows.value = result.items.filter((row) => row.record_kind !== 'public_reference')
    groupTotal.value = result.total
  } catch {
    if (seq === groupGeneration) {
      groupRows.value = []
      groupError.value = '读取本账号分组失败；可重新读取，不会切换到其他账号。'
    }
  } finally {
    if (seq === groupGeneration) groupLoading.value = false
  }
}

async function create() {
  if (!accounts.value || !editingName.value.trim()) return
  saving.value = true
  error.value = null
  try {
    const result = await createSiteAccount(props.siteId, {
      display_name: editingName.value.trim(),
      expected_version: 0,
    })
    await load(result.id)
  } catch {
    error.value = '创建账号失败。现有站点连接保持不变；请核对名称后重试。'
  } finally {
    saving.value = false
  }
}

async function rename() {
  const current = selected.value
  if (!current || !editingName.value.trim() || editingName.value.trim() === current.display_name) return
  saving.value = true
  error.value = null
  try {
    await renameSiteAccount(props.siteId, current.id, {
      display_name: editingName.value.trim(),
      expected_version: current.version,
    })
    await load(current.id)
  } catch {
    error.value = '保存账号名称失败或版本已变化；请重新读取后再编辑。'
  } finally {
    saving.value = false
  }
}

async function resolveLegacy() {
  if (!legacyTargetId.value || !legacyConfirmed.value) return
  saving.value=true
  legacyError.value=null
  try {
    const target=accounts.value?.items.find((item)=>item.id===legacyTargetId.value)
    if(!target){legacyError.value='请选择当前站点中明确的目标账号。';return}
    await confirmLegacyAccountOwnership(props.siteId,target.id,target.version)
    legacyDialogOpen.value=false
    legacyTargetId.value=''
    legacyConfirmed.value=false
    await load(selectedId.value)
  } catch {
    legacyError.value='旧连接归属未迁移；连接与许可状态保持不变。请重新读取并核实。'
  } finally { saving.value=false }
}

async function addGroup() {
  const account = selected.value
  if (!account || !groupKey.value.trim() || !groupName.value.trim()) return
  saving.value = true
  error.value = null
  try {
    await createAccountGroup(props.siteId, account.id, {
      expected_parent_version: account.version,
      stable_key: groupKey.value.trim(),
      display_name: groupName.value.trim(),
    })
    groupKey.value = ''
    groupName.value = ''
    await loadGroups()
  } catch {
    error.value = '添加账号分组失败；请核对稳定键或重新读取账号版本。'
  } finally {
    saving.value = false
  }
}

watch(() => props.siteId, () => {
  groupController?.abort()
  groupGeneration++
  groupRows.value = []
  groupTotal.value = 0
  accounts.value = null
  selectedId.value = ''
  editingName.value = ''
  void load()
})
watch(selectedId, (id) => {
  editingName.value = accounts.value?.items.find((item) => item.id === id)?.display_name ?? ''
  groupRows.value = []
  groupTotal.value = 0
  void loadGroups(1)
}, { flush: 'sync' })
onMounted(() => void load())
onBeforeUnmount(() => {
  controller?.abort()
  groupController?.abort()
  generation++
  groupGeneration++
})
</script>

<template>
  <section class="space-y-4" aria-label="站点账号与独立上游连接">
    <header class="flex flex-wrap items-start justify-between gap-2">
      <div>
        <h3 class="font-semibold">{{ siteName }} · 账号与渠道</h3>
        <p class="text-sm text-muted-foreground">每个账号使用独立连接作用域。来源归属不等于授权。</p>
      </div>
      <Button variant="outline" :disabled="loading" @click="load()">{{ loading ? '读取中…' : '重新读取账号' }}</Button>
    </header>
    <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
    <div v-if="accounts?.legacy_pending" class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950">
      <span>此站点存在旧站级连接，尚不能映射到账号；它不会用于下方任何账号。</span>
      <Button variant="outline" size="sm" @click="legacyDialogOpen = true">核对并选择唯一归属账号</Button>
    </div>
    <div role="status" class="rounded-md border-l-2 border-muted-foreground/40 bg-muted/40 px-3 py-2 text-sm">
      <p class="font-medium">账号分组自动同步尚不可用</p>
      <p class="mt-1 text-xs text-muted-foreground">当前只读接入验证没有对应的账号分组读取接口和后台消费任务。保存连接或验证许可不会同步分组；此处只显示已导入或目录中已有的数据。</p>
    </div>
    <div v-if="accounts" class="grid gap-4 lg:grid-cols-[minmax(15rem,0.8fr)_minmax(0,1.2fr)]">
      <div class="space-y-3 rounded-lg border p-3">
        <div v-if="accounts?.items.length" class="space-y-1">
          <label class="block space-y-1 text-sm"><span>所选账号显示名称</span><Input v-model="editingName" autocomplete="off" /></label>
          <Button v-if="selected" variant="outline" size="sm" :disabled="saving || !editingName.trim() || editingName.trim()===selected.display_name" @click="rename">保存账号名称</Button>
          <span class="block text-xs text-muted-foreground">账号独立连接按此 ID 隔离；更名不会重绑或迁移。</span>
        </div>
        <div v-else-if="accounts?.legacy_pending" class="space-y-2 rounded border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950">
          <span>此站点有一个未确认的站点级旧连接。它不会出现在任何账号详情中。</span>
          <Button variant="outline" size="sm" @click="legacyDialogOpen=true">核对唯一归属</Button>
        </div>
        <label class="block space-y-1 text-sm">
          <span>选择账号</span>
          <select v-model="selectedId" class="flex h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm">
            <option v-if="!accounts?.items.length" value="">新建账号…</option>
            <option v-for="account in accounts.items" :key="account.id" :value="account.id">
              {{ account.display_name }}{{ account.channel_id ? ` · 来源渠道 ${account.channel_id}` : '' }}
            </option>
          </select>
        </label>
        <label class="block space-y-1 text-sm">
          <span>{{ selected ? '当前账号' : '新账号名称' }}</span>
          <Input v-model="editingName" autocomplete="off" />
        </label>
        <div class="flex flex-wrap gap-2">
          <Button v-if="!selected" :disabled="saving || !editingName.trim()" @click="create">创建独立账号</Button>
        </div>
        <ul v-if="selected" class="space-y-1 border-t pt-3 text-xs text-muted-foreground">
          <li>账号 ID：{{ selected.id }}</li>
          <li>来源：{{ selected.source ?? '人工创建' }}</li>
            <li>来源渠道：{{ selected.channel_id ?? '未设置' }}</li>
            <li>来源平台：{{ selected.platform ?? '未知' }}</li>
          <li>本账号连接：{{ selected.configured ? `已保存 · ${selected.verified_at}` : '未配置' }}</li>
        </ul>
        <section v-if="selected" class="space-y-2 border-t pt-3" aria-label="所选账号分组">
          <h4 class="text-sm font-medium">该账号的分组</h4>
          <p v-if="groupLoading" role="status" class="text-xs text-muted-foreground">读取分组…</p>
          <p v-else-if="groupError" role="alert" class="text-xs text-destructive">{{ groupError }}</p>
          <p v-else-if="!groupRows.length" class="text-xs text-muted-foreground">没有与此账号关联的目录分组。其他账号的同名分组不会显示在此处。</p>
          <ul v-else class="space-y-1">
            <li v-for="group in groupRows" :key="group.row_id">
              <div class="flex min-w-0 flex-wrap items-start justify-between gap-2 border-t py-2 first:border-t-0">
                <div class="min-w-0">
                  <p class="font-medium">{{ group.group_name }} <span class="font-normal text-muted-foreground">· 原始倍率 {{ formatMultiplier(group.raw_multiplier) ?? '未知' }}</span></p>
                  <p class="break-all text-xs text-muted-foreground">上游组 {{ group.upstream_key }} · {{ group.line_count }} 个模型 · {{ group.source_references[0]?.source ?? '出处未知' }} · {{ group.source_references[0]?.captured_at ? formatTimestamp(group.source_references[0].captured_at) : '时间未知' }}</p>
                </div>
                <Button v-if="group.group_id" variant="ghost" size="sm" class="h-auto whitespace-normal text-left" @click="emit('open-group', { siteId: props.siteId, groupId: group.group_id })">查看分组</Button>
              </div>
            </li>
          </ul>
          <div v-if="groupTotal > 0" class="flex flex-wrap items-center justify-between gap-2 border-t pt-2 text-xs text-muted-foreground">
            <span>本页 {{ groupRows.length }} 条 / 共 {{ groupTotal }} 条</span>
            <div class="flex gap-2">
              <Button variant="outline" size="sm" :disabled="groupLoading || groupPage <= 1" @click="loadGroups(groupPage - 1)">上一页</Button>
              <Button variant="outline" size="sm" :disabled="groupLoading || groupPage * 25 >= groupTotal" @click="loadGroups(groupPage + 1)">下一页</Button>
            </div>
          </div>
          <details class="rounded-md border p-2">
            <summary class="cursor-pointer text-sm">新增本账号分组</summary>
            <div class="mt-2 space-y-2">
              <label class="block space-y-1 text-xs"><span>上游稳定组键</span><Input v-model="groupKey" autocomplete="off" /></label>
              <label class="block space-y-1 text-xs"><span>显示名称</span><Input v-model="groupName" /></label>
              <Button size="sm" :disabled="saving || !groupKey.trim() || !groupName.trim()" @click="addGroup">创建分组</Button>
            </div>
          </details>
        </section>
        <div v-else class="space-y-2 text-xs text-muted-foreground">
          <p>尚未创建的账号没有凭据或接入权限。</p>
          <p v-if="accounts?.legacy_pending" class="rounded border border-amber-300 bg-amber-50 p-2 text-amber-950">旧站点连接归属待确认。需先创建独立账号，再在下方明确确认该账号唯一接收旧连接；不会复制到其他账号。</p>
        </div>
      </div>
          <SiteApiConnectionPanel
        v-if="selected"
        :key="`${siteId}:${selected.id}`"
        :site-id="siteId"
        :account-id="selected.id"
        :api="connectionApi"
      />
      <p v-else class="rounded-md border p-4 text-sm text-muted-foreground">
        创建并选择账号后，才可在该账号的独立作用域配置 API 连接。站点级连接不会自动回填。
      </p>
    </div>
    <p v-else-if="loading" role="status" class="text-sm text-muted-foreground">正在读取账号…</p>
    <Dialog :open="legacyDialogOpen" @update:open="(open) => { if (!open) legacyDialogOpen=false }">
      <DialogContent>
        <DialogTitle>将旧站级连接归属到一个账号</DialogTitle>
        <DialogDescription>只有确认旧连接及许可唯一属于该账号后才提交。系统不会读取、复制或显示密钥；迁移保留原密文和加密关联上下文，不会复制到其他账号。</DialogDescription>
        <div class="space-y-3">
          <label class="block space-y-1 text-sm"><span>选择唯一归属账号</span><select v-model="legacyTargetId" class="flex h-10 w-full rounded-md border bg-background px-3 py-2 text-sm"><option value="">请选择</option><option v-for="account in accounts?.items ?? []" :key="account.id" :value="account.id">{{ account.display_name }} · {{ account.channel_id ?? '人工账号' }}</option></select></label>
          <label class="flex items-start gap-2 text-sm"><input v-model="legacyConfirmed" type="checkbox" /><span>我确认旧连接只属于上述账号，且不是其他账号、共享渠道或未知来源。</span></label>
          <p v-if="legacyError" role="alert" class="text-sm text-destructive">{{ legacyError }}</p>
          <div class="flex justify-end gap-2"><Button variant="outline" @click="legacyDialogOpen=false">取消</Button><Button :disabled="saving || !legacyTargetId || !legacyConfirmed" @click="resolveLegacy">{{ saving ? '迁移中…' : '确认并迁移' }}</Button></div>
        </div>
      </DialogContent>
    </Dialog>
  </section>
</template>
