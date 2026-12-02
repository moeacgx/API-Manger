import { getCurrentScope, onScopeDispose, shallowRef } from 'vue'
import {
  authApi,
  type AuthApi,
  type AuthFailure,
  type LoginFailure,
  type LogoutFailure,
  type SessionUser,
} from '@/api/auth'
import { onSessionUnauthorized, rotateSessionEpoch } from '@/api/session-guard'

// 正式管理员会话状态机。身份只以服务端为准：
// - 启动与登录成功后都重读 GET /auth/session，角色来自该响应，不使用登录响应自行构造。
// - 浏览器不读取、不存储 cookie 值；密码只作为 signIn 的参数，不进入任何状态。
// - 受保护页面只在 authenticated 时挂载，并按 epoch 重新创建：新会话一定重新取数据，
//   旧会话的在途请求在代际切换时被取消，退出后迟来的响应不会写入新会话。

export type AnonymousReason = 'initial' | 'expired' | 'signed_out'

export type SessionState =
  /** 正在向服务端确认身份；此时不挂载任何受保护页面。 */
  | { phase: 'checking' }
  /** 无会话，显示登录入口。 */
  | { phase: 'anonymous'; reason: AnonymousReason }
  /** 读取会话失败（不是 401）：不能判断是否已登录，提供重试。 */
  | { phase: 'unavailable'; reason: AuthFailure | 'invalid_response'; status?: number }
  | { phase: 'authenticated'; user: SessionUser; epoch: number }
  | { phase: 'signing_out' }
  /** 服务端退出未确认：前端数据已清理，但会话可能仍然有效。 */
  | { phase: 'logout_unconfirmed'; reason: LogoutFailure }

export type LoginErrorReason = LoginFailure | 'session_not_established'

export type LoginStatus =
  | { phase: 'idle' }
  | { phase: 'submitting' }
  | { phase: 'error'; reason: LoginErrorReason; retryAfterSeconds?: number }

export interface UseSessionOptions {
  api?: AuthApi
  /** 默认创建后立即查询一次会话。 */
  autoStart?: boolean
}

export function useSession(options: UseSessionOptions = {}) {
  const api = options.api ?? authApi

  const state = shallowRef<SessionState>({ phase: 'checking' })
  const loginStatus = shallowRef<LoginStatus>({ phase: 'idle' })

  // 每次会话操作递增序号：只有最新一次操作的结果才允许写入状态。
  let sequence = 0
  let controller: AbortController | null = null

  function begin(): { id: number; signal: AbortSignal } {
    controller?.abort()
    const current = new AbortController()
    controller = current
    return { id: ++sequence, signal: current.signal }
  }

  /** 采用服务端返回的身份：新的会话代际，旧代际的在途请求在此被取消。 */
  function adopt(user: SessionUser) {
    const epoch = rotateSessionEpoch()
    loginStatus.value = { phase: 'idle' }
    state.value = { phase: 'authenticated', user, epoch }
  }

  /** 查询当前会话；启动、登录后读取、重试共用。 */
  async function refresh(): Promise<void> {
    const { id, signal } = begin()
    state.value = { phase: 'checking' }
    const result = await api.readSession({ signal })
    if (id !== sequence) return
    switch (result.kind) {
      case 'authenticated':
        adopt(result.user)
        break
      case 'anonymous':
        state.value = { phase: 'anonymous', reason: 'initial' }
        break
      case 'error':
        state.value = { phase: 'unavailable', reason: result.reason, status: result.status }
        break
      case 'cancelled':
        break
    }
  }

  /**
   * 登录。密码只在这次调用里存在：调用方拿到返回前就应已清空输入框。
   * 成功后必须重读会话，角色以 GET /auth/session 为准。
   */
  async function signIn(login: string, secret: string): Promise<void> {
    if (state.value.phase !== 'anonymous' || loginStatus.value.phase === 'submitting') return
    const { id, signal } = begin()
    loginStatus.value = { phase: 'submitting' }

    const result = await api.login({ login, password: secret }, { signal })
    if (id !== sequence) return
    if (result.kind === 'cancelled') {
      loginStatus.value = { phase: 'idle' }
      return
    }
    if (result.kind === 'error') {
      loginStatus.value = {
        phase: 'error',
        reason: result.reason,
        retryAfterSeconds: result.retryAfterSeconds,
      }
      return
    }

    const session = await api.readSession({ signal })
    if (id !== sequence) return
    switch (session.kind) {
      case 'authenticated':
        adopt(session.user)
        break
      case 'anonymous':
        // 登录被接受却读不到会话：不能当作已登录。
        loginStatus.value = { phase: 'error', reason: 'session_not_established' }
        break
      case 'error':
        // 服务端可能已建好会话但这次读取失败：交给“重试读取会话”，不猜测身份。
        loginStatus.value = { phase: 'idle' }
        state.value = { phase: 'unavailable', reason: session.reason, status: session.status }
        break
      case 'cancelled':
        loginStatus.value = { phase: 'idle' }
        break
    }
  }

  /**
   * 退出。先清理前端：结束当前代际（取消在途请求、卸载受保护页面），
   * 再请求服务端退出；只有服务端确认（204，或 401 表示会话本已失效）才算已退出。
   */
  async function signOut(): Promise<void> {
    const phase = state.value.phase
    if (phase !== 'authenticated' && phase !== 'logout_unconfirmed') return
    rotateSessionEpoch()
    const { id, signal } = begin()
    loginStatus.value = { phase: 'idle' }
    state.value = { phase: 'signing_out' }

    const result = await api.logout({ signal })
    if (id !== sequence) return
    switch (result.kind) {
      case 'ok':
      case 'already_ended':
        state.value = { phase: 'anonymous', reason: 'signed_out' }
        break
      case 'error':
        state.value = { phase: 'logout_unconfirmed', reason: result.reason }
        break
      case 'cancelled':
        state.value = { phase: 'logout_unconfirmed', reason: 'network' }
        break
    }
  }

  // 受保护请求收到 401（仅当前代际）：会话已失效，隔离旧状态并返回登录。
  const stopListening = onSessionUnauthorized(() => {
    if (state.value.phase !== 'authenticated') return
    controller?.abort()
    sequence++
    loginStatus.value = { phase: 'idle' }
    state.value = { phase: 'anonymous', reason: 'expired' }
  })

  function stop() {
    stopListening()
    sequence++
    controller?.abort()
    controller = null
  }

  if (getCurrentScope()) onScopeDispose(stop)
  if (options.autoStart !== false) void refresh()

  return { state, loginStatus, refresh, signIn, signOut, stop }
}

export type SessionController = ReturnType<typeof useSession>
