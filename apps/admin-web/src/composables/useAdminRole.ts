import { computed, getCurrentScope, onScopeDispose, ref } from 'vue'
import { authApi, type AuthApi } from '@/api/auth'

// 目录页的编辑入口只给管理员看。角色只读 GET /auth/session，不从调用方或本地存储推断。
// 这里单独读一次会话而不复用 useSession：后者会切换会话代际，属于外壳的职责；
// 这条路径只读，不改会话、不轮换代际。读取失败时隐藏编辑入口，写权限仍由服务端裁决。

export type AdminRolePhase = 'idle' | 'loading' | 'ready' | 'error'

export interface UseAdminRoleOptions {
  api?: AuthApi
  /** 默认等调用方显式 load()；打开站点详情时再读，避免普通浏览多发请求。 */
  autoLoad?: boolean
}

export function useAdminRole(options: UseAdminRoleOptions = {}) {
  const api = options.api ?? authApi

  const role = ref<string | null>(null)
  const phase = ref<AdminRolePhase>('idle')

  let stopped = false
  let sequence = 0
  let controller: AbortController | null = null
  /** 已经成功读过一次就不重复读；失败时允许下次再试。 */
  let settled = false

  async function load(): Promise<void> {
    if (stopped) return
    if (phase.value === 'loading') return
    if (settled && phase.value === 'ready') return

    controller?.abort()
    const current = new AbortController()
    controller = current
    const id = ++sequence
    phase.value = 'loading'

    const result = await api.readSession({ signal: current.signal })
    if (stopped || id !== sequence) return
    if (result.kind === 'authenticated') {
      role.value = result.user.role
      phase.value = 'ready'
      settled = true
      return
    }
    if (result.kind === 'anonymous') {
      role.value = null
      phase.value = 'ready'
      settled = true
      return
    }
    if (result.kind === 'cancelled') return
    // 读不到角色不等于没有权限：隐藏入口，保持可重试。
    role.value = null
    phase.value = 'error'
  }

  /** 只有服务端角色是 administrator 时才给出编辑入口；这只是显隐，不是授权。 */
  const canEdit = computed(() => phase.value === 'ready' && role.value === 'administrator')

  function stop(): void {
    stopped = true
    sequence++
    controller?.abort()
    controller = null
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoLoad !== false) void load()

  return { role, phase, canEdit, load, stop }
}

export type AdminRoleController = ReturnType<typeof useAdminRole>
