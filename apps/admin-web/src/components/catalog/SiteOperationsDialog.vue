<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, watch } from 'vue'
import { X } from '@lucide/vue'
import type { CatalogMetadata, SiteSummary } from '@/api/catalog'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useAdminRole } from '@/composables/useAdminRole'
import { collectionStatus, siteEntryText } from '@/lib/catalog-format'
import MetadataEditorDialog from './MetadataEditorDialog.vue'
import SiteAccountManager from './SiteAccountManager.vue'
import SiteGroupBrowser from './SiteGroupBrowser.vue'
import AccountSyncPanel from './AccountSyncPanel.vue'
import SiteTokenHistory from './SiteTokenHistory.vue'
import SiteIcon from './SiteIcon.vue'

const props = defineProps<{
  site: SiteSummary
  initialPanel: 'groups' | 'accounts' | 'edit'
  admin: boolean
  refreshing: boolean
}>()
const emit = defineEmits<{
  close: []
  detail: [groupId?: string]
  saved: [metadata: CatalogMetadata]
  'access-changed': []
  'group-created': []
}>()
const name = ref(props.site.name)
const panel = ref<typeof props.initialPanel | 'tokens'>(props.admin ? props.initialPanel : 'groups')
const manager = ref<InstanceType<typeof SiteAccountManager> | null>(null)
const editor = ref<InstanceType<typeof MetadataEditorDialog> | null>(null)
const content = ref<HTMLElement | null>(null)
const accountId = ref('')
const accounts = computed(() => manager.value?.accounts?.items)
const currentAccount = computed(() => accounts.value?.find(item => item.id === accountId.value))
const role = useAdminRole({ autoLoad: false })
const scope = computed(() => accounts.value ? (accounts.value.some(item => item.configured) ? 'collected' : 'uncollected') : props.site.collection_state)
const busy = computed(() => props.refreshing || !!manager.value?.busy || !!editor.value?.saving)
const dirty = computed(() => !!manager.value?.dirty || !!editor.value?.dirty)
const pending = shallowRef<{ action: () => void; accountOnly: boolean } | null>(null)
const keepButton = ref<InstanceType<typeof Button> | null>(null)
let lastFocus: HTMLElement | null = null

watch(panel, value => {
  if (value === 'edit' && props.admin) void role.load()
  if (content.value) content.value.scrollTop = 0
}, { immediate: true })
watch(() => manager.value?.selectedId, id => {
  if (panel.value === 'accounts' || panel.value === 'tokens' || accountId.value) accountId.value = id ?? ''
})
watch(accounts, (items, previous) => {
  if (items && !previous && (scope.value !== props.site.collection_state ||
    (props.site.account_count != null && items.length !== props.site.account_count) ||
    (props.site.configured_count != null && items.filter(item => item.configured).length !== props.site.configured_count))) {
    emit('access-changed')
  }
})

function request(action: () => void, accountOnly = false) {
  if (busy.value || pending.value) return
  if (!(accountOnly ? manager.value?.dirty : dirty.value)) return action()
  lastFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
  pending.value = { action, accountOnly }
  void nextTick(() => keepButton.value?.$el?.focus({ preventScroll: true }))
}
function resolve(discard: boolean) {
  const next = pending.value
  pending.value = null
  if (discard) next?.action()
  void nextTick(() => {
    if (lastFocus?.isConnected) lastFocus.focus({ preventScroll: true })
    else content.value?.querySelector<HTMLElement>('[data-state="active"]')?.focus({ preventScroll: true })
  })
}
function close() {
  if (pending.value) resolve(false)
  else request(() => emit('close'))
}
function switchAccount(id: string) {
  const current = manager.value
  if (!current || current.loading || busy.value) return
  if (id === current.selectedId) {
    accountId.value = id
    return
  }
  request(() => {
    current.selectAccount(id)
    accountId.value = current.selectedId
  }, true)
}
function filterAccount(event: Event) {
  const field = event.currentTarget as HTMLSelectElement
  const id = field.value
  field.value = accountId.value
  if (!id) accountId.value = ''
  else switchAccount(id)
}
function switchPanel(value: string | number) {
  if (busy.value || pending.value || !props.admin) return
  if (value !== 'groups' && value !== 'tokens' && value !== 'edit' && value !== 'accounts') return
  if (value === 'accounts' || value === 'tokens' || panel.value === 'accounts') accountId.value = manager.value?.selectedId ?? ''
  panel.value = value
}
function jumpTo(value: 'groups' | 'accounts') {
  switchPanel(value)
  void nextTick(() => content.value?.parentElement?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus({ preventScroll: true }))
}
function saved(metadata: CatalogMetadata) {
  if (metadata.kind !== 'site' || metadata.id !== props.site.id) return
  name.value = metadata.display_name
  emit('saved', metadata)
}
</script>

<template>
  <Dialog :open="true" @update:open="open => { if (!open) close() }">
    <DialogContent class="site-dialog max-h-[94dvh] w-[min(96vw,72rem)] min-w-0 overflow-hidden rounded-xl [overflow-wrap:anywhere]"
      @close-auto-focus="(event: Event) => event.preventDefault()" @escape-key-down="(event: KeyboardEvent) => { if (busy) event.preventDefault() }">
      <header class="flex shrink-0 items-center gap-3 px-4 py-3 sm:px-5">
        <SiteIcon :site-id="site.id" :name="name" />
        <div class="min-w-0 flex-1">
          <DialogTitle class="line-clamp-2" :title="name">{{ name }}</DialogTitle>
          <DialogDescription class="truncate text-xs" :title="siteEntryText(site.entry_url)">{{ siteEntryText(site.entry_url, true) }} · {{ collectionStatus(scope).text }}</DialogDescription>
        </div>
        <Button variant="ghost" size="sm" :disabled="busy" aria-label="关闭站点弹窗" @click="close"><X aria-hidden="true" /></Button>
      </header>
      <Tabs :model-value="panel" class="flex min-h-0 flex-col" :inert="!!pending || refreshing" @update:model-value="switchPanel">
        <TabsList aria-label="站点操作" class="shrink-0 rounded-none border-b bg-card px-2 py-0 [&_[role=tab]]:rounded-none [&_[role=tab]]:border-b-2 [&_[role=tab]]:border-transparent [&_[role=tab]]:px-2 [&_[aria-selected=true]]:border-primary [&_[aria-selected=true]]:text-primary [&_[aria-selected=true]]:shadow-none">
          <TabsTrigger value="groups" :disabled="busy">分组</TabsTrigger>
          <TabsTrigger v-if="admin" value="tokens" :disabled="busy">令牌</TabsTrigger>
          <TabsTrigger v-if="admin" value="accounts" :disabled="busy">账号与接入</TabsTrigger>
          <TabsTrigger v-if="admin" value="edit" :disabled="busy">编辑资料</TabsTrigger>
        </TabsList>
        <div ref="content" class="min-h-0 overflow-y-auto overscroll-contain p-4 sm:p-5">
          <div v-if="admin && (panel === 'groups' || panel === 'tokens')" class="mb-3">
            <p v-if="manager?.error" class="text-xs text-destructive" role="alert">账号列表读取失败，可在「账号与接入」中重试。</p>
            <p v-else-if="!accounts || manager?.loading" role="status" class="text-sm">正在读取账号…</p>
            <label v-else-if="accounts.length" class="flex min-w-0 items-center gap-2 text-sm">账号
              <select :value="accountId" :disabled="manager?.loading" class="h-10 min-w-0 flex-1 rounded-md border bg-background px-2" @change="filterAccount">
                <option v-if="panel === 'groups'" value="">站点目录（全部分组）</option>
                <option v-else disabled value="">选择账号查看令牌</option>
                <option v-for="account in accounts" :key="account.id" :value="account.id">{{ account.display_name }}{{ account.channel_id ? ` · 渠道 ${account.channel_id}` : '' }}{{ account.configured ? '' : ' · 待接入' }}</option>
              </select>
            </label>
            <p v-else-if="panel === 'tokens'" class="text-sm">尚未接入账号，无法关联令牌历史。</p>
          </div>
          <TabsContent value="groups" class="space-y-3">
            <SiteGroupBrowser v-if="panel === 'groups' && !accountId" :site="site" account-id="" @detail="id => request(() => emit('detail', id))" />
            <template v-else-if="admin && panel === 'groups' && currentAccount && !manager?.error && !manager?.loading">
              <AccountSyncPanel :key="accountId" :site-id="site.id" :site="site" :account-id="accountId"
                :account-name="currentAccount.display_name" panel="groups" @access="jumpTo('accounts')" />
              <details :key="`local-${accountId}`" :open="!currentAccount.configured" class="space-y-3 rounded-lg border p-3">
                <summary class="cursor-pointer text-sm font-medium">本地目录与导入历史 · {{ currentAccount.display_name }}</summary>
                <SiteGroupBrowser :site="site" :account-id="accountId" @detail="id => request(() => emit('detail', id))" />
              </details>
            </template>
          </TabsContent>
          <TabsContent v-if="admin" value="tokens" class="space-y-3">
            <template v-if="panel === 'tokens' && currentAccount && !manager?.loading && !manager?.error">
              <AccountSyncPanel :key="accountId" :site-id="site.id" :account-id="accountId"
                :account-name="currentAccount.display_name" panel="tokens" @access="jumpTo('accounts')" />
              <details :key="`history-${accountId}`" :open="!currentAccount.configured" class="space-y-3 rounded-lg border p-3">
                <summary class="cursor-pointer text-sm font-medium">APW 导入历史 · {{ currentAccount.display_name }}</summary>
                <SiteTokenHistory :site-id="site.id" :account-id="accountId" />
              </details>
            </template>
          </TabsContent>
          <TabsContent v-if="admin" value="accounts" force-mount class="data-[state=inactive]:hidden">
            <SiteAccountManager ref="manager" embedded :active="panel === 'accounts'" :site-id="site.id" :site-name="name"
              @switch-account="switchAccount" @view-groups="jumpTo('groups')" @group-created="emit('group-created')"
              @access-changed="emit('access-changed')" @reload-accounts="request(() => manager?.reloadAccounts(), true)" />
          </TabsContent>
          <TabsContent v-if="admin" value="edit" force-mount class="data-[state=inactive]:hidden">
            <MetadataEditorDialog v-if="role.canEdit.value" ref="editor" open embedded :target="{ kind: 'site', id: site.id, name }" @saved="saved" />
            <p v-else-if="role.phase.value === 'loading'" role="status">正在核对编辑权限…</p>
            <p v-else class="text-sm text-muted-foreground">未确认管理员编辑权限。
              <Button v-if="role.phase.value === 'error'" size="sm" variant="outline" @click="role.load()">重新核对</Button>
            </p>
          </TabsContent>
        </div>
      </Tabs>
      <footer class="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t bg-muted/30 px-4 py-2 text-xs sm:px-5">
        <template v-if="pending">
          <span role="alert" class="mr-auto">{{ pending.accountOnly ? '继续会丢弃当前账号的草稿。' : '离开会丢弃未保存的更改。' }}</span>
          <Button ref="keepButton" size="sm" @click="resolve(false)">继续编辑</Button>
          <Button variant="outline" size="sm" @click="resolve(true)">放弃更改</Button>
        </template>
        <template v-else>
          <span v-if="busy || dirty" role="status" class="mr-auto text-muted-foreground">{{ refreshing ? '正在更新站点库…' : busy ? '正在提交…' : '有未保存的更改' }}</span>
          <Button v-if="panel === 'groups'" variant="ghost" size="sm" :disabled="busy" @click="request(() => emit('detail'))">完整详情</Button>
          <Button variant="outline" size="sm" :disabled="busy" @click="close">关闭</Button>
          <Button v-if="admin && panel === 'groups'" size="sm" :disabled="busy" @click="jumpTo('accounts')">{{ scope === 'collected' ? '账号与接入' : '配置登录并收录' }}</Button>
        </template>
      </footer>
    </DialogContent>
  </Dialog>
</template>

<style scoped>
@media (max-height: 440px) {
  header, footer { padding-block: 4px; }
}
</style>
