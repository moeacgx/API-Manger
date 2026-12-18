<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { fetchGroupCatalog, fetchSiteAccounts, createAccountGroup, createSiteAccount, confirmLegacyAccountOwnership, renameSiteAccount, type GroupCatalogRow, type SiteAccounts } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import SiteApiConnectionPanel from './SiteApiConnectionPanel.vue'
import AccountSyncPanel from './AccountSyncPanel.vue'
import type { SiteConnection, SiteConnectionApi } from '@/api/site-api-connection'
import { formatMultiplier, formatTimestamp } from '@/lib/catalog-format'

const props = defineProps<{ siteId: string; siteName: string; connectionApi?: SiteConnectionApi; embedded?: boolean; active?: boolean }>()
const emit = defineEmits<{
  'open-group': [target: { siteId: string; groupId: string }]
  'view-groups': [accountId: string]
  'group-created': [accountId: string]
  'switch-account': [accountId: string]
  'reload-accounts': []
  'access-changed': [siteId: string]
}>()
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
const connection = ref<InstanceType<typeof SiteApiConnectionPanel> | null>(null)
const busy = computed(() => saving.value || !!connection.value?.saving)
const dirty = computed(() => !!connection.value?.dirty || !!groupKey.value || !!groupName.value ||
  editingName.value !== (selected.value?.display_name ?? ''))
const connectionId = ref('')
const connectionRevision = ref(0)
const syncRevision = ref(0)
// 分组页只读账号清单，进入账号页才读所选连接。同一账号往返页签保留草稿。
watch([selectedId, () => props.active], ([id, active]) => {
  if (id !== connectionId.value) connectionId.value = ''
  if (active || !props.embedded) connectionId.value = id
}, { immediate: true, flush: 'sync' })
function selectAccount(id: string) {
  if (busy.value || loading.value || (id && !accounts.value?.items.some(item => item.id === id))) return
  selectedId.value = id
}
function onSelect(event: Event) {
  const field = event.currentTarget as HTMLSelectElement
  const id = field.value
  field.value = selectedId.value
  if (props.embedded) emit('switch-account', id)
  else selectAccount(id)
}
function connectionSaved(record: SiteConnection) {
  const account = selected.value
  if (!account || record.site_id !== props.siteId || record.account_id !== account.id) return
  account.configured = !!record.connection
  account.verified_at = record.connection?.verified_at ?? null
  syncRevision.value++
  if (props.embedded && account.configured) emit('view-groups', account.id)
  emit('access-changed', props.siteId)
}
defineExpose({ accounts, selectedId, selectAccount, busy, dirty, loading, error, reloadAccounts })

function reloadAccounts() {
  if (busy.value || loading.value) return
  if (props.embedded) {
    groupKey.value = ''
    groupName.value = ''
    editingName.value = selected.value?.display_name ?? ''
    connectionRevision.value++
  }
  void load()
}

async function load(preferId?: string) {
  controller?.abort()
  const current = new AbortController()
  controller = current
  const seq = ++generation
  loading.value = true
  error.value = null
  try {
    const data = await fetchSiteAccounts(props.siteId, { signal: current.signal })
    if (seq !== generation || current.signal.aborted) return
    if (data.site_id !== props.siteId || data.items.some(item => typeof item.id !== 'string' || !item.id.trim() || typeof item.configured !== 'boolean') ||
      new Set(data.items.map(item => item.id)).size !== data.items.length) throw new Error('账号归属异常')
    const previous = accounts.value
    accounts.value = data
    if (previous && (previous.items.length !== data.items.length ||
      previous.items.filter(item => item.configured).length !== data.items.filter(item => item.configured).length)) {
      emit('access-changed', props.siteId)
    }
    const preferred = preferId ?? selectedId.value
    const nextId = data.items.some((item) => item.id === preferred)
      ? preferred
      : preferred ? '' : data.items[0]?.id ?? ''
    const selectionChanged = selectedId.value !== nextId
    selectedId.value = nextId
    editingName.value = data.items.find((item) => item.id === nextId)?.display_name ?? ''
    if (!selectionChanged && !props.embedded) await loadGroups()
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
    const result = await fetchGroupCatalog({
      scope: 'all', site_id: props.siteId, account_id: account.id, source_records: true, page, limit: 25,
    }, { signal: current.signal })
    if (seq !== groupGeneration || selectedId.value !== account.id) return
    if (result.items.some(row => row.site_id !== props.siteId || row.account_id !== account.id || row.record_kind !== 'account_group')) throw new Error('分组归属异常')
    groupRows.value = result.items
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
  if (busy.value || !accounts.value || !editingName.value.trim()) return
  const seq = generation
  saving.value = true
  error.value = null
  try {
    const result = await createSiteAccount(props.siteId, {
      display_name: editingName.value.trim(),
      expected_version: 0,
    })
    if (seq !== generation) return
    if (result.site_id !== props.siteId || !result.id) throw new Error('账号归属异常')
    await load(result.id)
  } catch {
    if (seq === generation) error.value = '创建账号结果未确认，请重新读取账号后核对。'
  } finally {
    saving.value = false
  }
}

async function rename() {
  const current = selected.value
  if (busy.value || !current || !editingName.value.trim() || editingName.value.trim() === current.display_name) return
  const seq = generation
  saving.value = true
  error.value = null
  try {
    const result = await renameSiteAccount(props.siteId, current.id, {
      display_name: editingName.value.trim(),
      expected_version: current.version,
    })
    if (seq !== generation) return
    if (result.site_id !== props.siteId || result.id !== current.id) throw new Error('账号归属异常')
    await load(current.id)
  } catch {
    if (seq === generation) error.value = '保存账号名称失败或版本已变化，请重新读取后再编辑。'
  } finally {
    saving.value = false
  }
}

async function resolveLegacy() {
  if (busy.value || !legacyTargetId.value || !legacyConfirmed.value) return
  const seq = generation
  saving.value=true
  legacyError.value=null
  try {
    const target=accounts.value?.items.find((item)=>item.id===legacyTargetId.value)
    if(!target){legacyError.value='请选择当前站点中明确的目标账号。';return}
    const result = await confirmLegacyAccountOwnership(props.siteId,target.id,target.version)
    if (seq !== generation) return
    if (result.site_id !== props.siteId || result.id !== target.id) throw new Error('账号归属异常')
    if (target.id === selectedId.value) connectionRevision.value++
    legacyDialogOpen.value=false
    legacyTargetId.value=''
    legacyConfirmed.value=false
    await load(selectedId.value)
  } catch {
    if (seq === generation) legacyError.value = '旧连接归属变更结果未确认，请重新读取并核实。'
  } finally { saving.value=false }
}

async function addGroup() {
  const account = selected.value
  if (busy.value || !account || !groupKey.value.trim() || !groupName.value.trim()) return
  const seq = generation
  saving.value = true
  error.value = null
  try {
    const result = await createAccountGroup(props.siteId, account.id, {
      expected_parent_version: account.version,
      stable_key: groupKey.value.trim(),
      display_name: groupName.value.trim(),
    })
    if (seq !== generation || selectedId.value !== account.id) return
    if (result.site_id !== props.siteId || result.account_id !== account.id) throw new Error('分组归属异常')
    groupKey.value = ''
    groupName.value = ''
    if (props.embedded) emit('group-created', account.id)
    else await loadGroups()
  } catch {
    if (seq === generation) error.value = '添加账号分组结果未确认，请核对稳定键或重新读取账号版本。'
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
  legacyDialogOpen.value = false
  legacyConfirmed.value = false
  legacyTargetId.value = ''
  selectedId.value = ''
  editingName.value = ''
  void load()
})
watch(selectedId, (id) => {
  error.value = null
  groupName.value = ''
  groupKey.value = ''
  editingName.value = accounts.value?.items.find((item) => item.id === id)?.display_name ?? ''
  groupRows.value = []
  groupTotal.value = 0
  if (!props.embedded) void loadGroups(1)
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
        <p class="text-sm text-muted-foreground">选择或创建账号，然后保存登录信息。任一可见账号保存后，站点即归入已收录。</p>
      </div>
      <Button variant="outline" :disabled="loading || busy" @click="embedded ? emit('reload-accounts') : reloadAccounts()">{{ loading ? '读取中…' : '重新读取账号' }}</Button>
    </header>
    <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
    <div v-if="accounts?.legacy_pending" class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-300 bg-amber-50 p-3 text-sm text-amber-950">
      <span>此站点存在旧站级连接，尚不能映射到账号；它不会用于下方任何账号。</span>
      <Button variant="outline" size="sm" :disabled="busy || loading || (embedded && dirty)" @click="legacyDialogOpen = true">核对并选择唯一归属账号</Button>
    </div>
    <div v-if="accounts" class="grid min-w-0 gap-4 [overflow-wrap:anywhere]" :class="embedded ? 'grid-cols-1' : 'lg:grid-cols-[minmax(15rem,0.8fr)_minmax(0,1.2fr)]'">
      <fieldset :disabled="busy || loading" class="min-w-0 space-y-3 rounded-lg border p-3">
        <label class="block space-y-1 text-sm">
          <span>选择账号</span>
          <select :value="selectedId" class="flex h-10 w-full min-w-0 rounded-md border border-input bg-background px-3 py-2 text-sm" @change="onSelect">
            <option v-if="embedded || !selected" value="">新建账号…</option>
            <option v-for="account in accounts.items" :key="account.id" :value="account.id">
              {{ account.display_name }}{{ account.channel_id ? ` · 来源渠道 ${account.channel_id}` : '' }} · {{ account.configured ? '登录信息已保存' : '尚未保存登录信息' }} · {{ account.id }}
            </option>
          </select>
        </label>
        <label class="block space-y-1 text-sm">
          <span>{{ selected ? '所选账号显示名称' : '新账号名称' }}</span>
          <Input v-model="editingName" autocomplete="off" />
        </label>
        <div class="flex flex-wrap gap-2">
          <Button v-if="!selected" :disabled="saving || !editingName.trim()" @click="create">创建独立账号</Button>
          <template v-else>
            <Button variant="outline" size="sm" :disabled="!editingName.trim() || editingName.trim() === selected.display_name" @click="rename">保存账号名称</Button>
            <Button v-if="embedded" variant="outline" size="sm" @click="emit('view-groups', selected.id)">看分组</Button>
          </template>
        </div>
        <ul v-if="selected" class="space-y-1 border-t pt-3 text-xs text-muted-foreground">
          <li>账号 ID：{{ selected.id }}</li>
          <li>来源：{{ selected.source ?? '人工创建' }}</li>
            <li>来源渠道：{{ selected.channel_id ?? '未设置' }}</li>
            <li>来源平台：{{ selected.platform ?? '未知' }}</li>
          <li>本账号登录信息：{{ selected.configured ? `已保存 · ${formatTimestamp(selected.verified_at)}` : '尚未保存' }}</li>
        </ul>
        <AccountSyncPanel v-if="selected?.configured && (!embedded || active) && !loading" :key="JSON.stringify([siteId, selected.id, syncRevision])"
          :site-id="siteId" :account-id="selected.id" :account-name="selected.display_name" panel="accounts" />
        <section v-if="selected" class="space-y-2 border-t pt-3" aria-label="所选账号分组">
          <template v-if="!embedded">
          <h4 class="text-sm font-medium">本地目录分组 <span class="text-xs font-normal text-muted-foreground">含索引已排除的分组</span></h4>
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
          </template>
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
      </fieldset>
      <SiteApiConnectionPanel
        v-if="selected && connectionId === selected.id"
        ref="connection"
        :key="JSON.stringify([siteId, selected.id, connectionRevision])"
        :inert="saving || loading"
        :site-id="siteId"
        :account-id="selected.id"
        :api="connectionApi"
        @saved="connectionSaved"
      />
      <p v-else-if="!selected" class="rounded-md border p-4 text-sm text-muted-foreground">
        创建并选择账号后，才可在该账号的独立作用域配置 API 连接。站点级连接不会自动回填。
      </p>
    </div>
    <p v-else-if="loading" role="status" class="text-sm text-muted-foreground">正在读取账号…</p>
    <Dialog :open="legacyDialogOpen" @update:open="(open) => { if (!open && !saving) legacyDialogOpen=false }">
      <DialogContent class="space-y-3 p-4">
        <DialogTitle>将旧站级连接归属到一个账号</DialogTitle>
        <DialogDescription>只有确认旧连接及许可唯一属于该账号后才提交。系统不会读取、复制或显示密钥；迁移保留原密文和加密关联上下文，不会复制到其他账号。</DialogDescription>
        <fieldset :disabled="saving" class="min-w-0 space-y-3">
          <label class="block space-y-1 text-sm"><span>选择唯一归属账号</span><select v-model="legacyTargetId" class="flex h-10 w-full rounded-md border bg-background px-3 py-2 text-sm"><option value="">请选择</option><option v-for="account in accounts?.items ?? []" :key="account.id" :value="account.id">{{ account.display_name }} · {{ account.channel_id ?? '人工账号' }}</option></select></label>
          <label class="flex items-start gap-2 text-sm"><input v-model="legacyConfirmed" type="checkbox" /><span>我确认旧连接只属于上述账号，且不是其他账号、共享渠道或未知来源。</span></label>
          <p v-if="legacyError" role="alert" class="text-sm text-destructive">{{ legacyError }}</p>
          <div class="flex justify-end gap-2"><Button variant="outline" @click="legacyDialogOpen=false">取消</Button><Button :disabled="saving || !legacyTargetId || !legacyConfirmed" @click="resolveLegacy">{{ saving ? '迁移中…' : '确认并迁移' }}</Button></div>
        </fieldset>
      </DialogContent>
    </Dialog>
  </section>
</template>
