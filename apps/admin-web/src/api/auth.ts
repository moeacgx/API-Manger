// 正式管理员会话客户端，契约见 docs/admin-access.md（#22 的 Rust 基准）。
//
// - GET  /api/v1/auth/session  同源 cookie 查询；200 {id, login, role}，无效/过期 401。
// - POST /api/v1/auth/login    JSON {login, password}；成功只通过 HttpOnly Set-Cookie 建会话，
//                              响应体不用于判断身份——调用方必须随后重读会话。
// - POST /api/v1/auth/logout   成功 204 并清 cookie；401 表示会话本来就已失效。
//
// 约定：
// - 浏览器代码不读取、不存储 cookie；密码只作为本次调用的参数，请求体构造后立即交给 fetch，
//   不进入 URL、存储、日志、错误对象或模块级状态。
// - 失败只返回固定分类，不回显服务端正文或原始异常。
// - 登录与退出的 Origin 由浏览器在同源 POST 中自动发送，必须与后端 AUTH_ORIGIN 完全一致。

import { sendIdentity, TransportError } from './http'

export const AUTH_BASE = '/api/v1/auth'
export const DEFAULT_AUTH_TIMEOUT_MS = 8000

export interface SessionUser {
  id: number
  login: string
  role: string
  personal?: { instance_id: number; stable_key: string }
}

export interface AuthRequestOptions {
  signal?: AbortSignal
  timeoutMs?: number
  fetchImpl?: typeof fetch
}

export type AuthFailure = 'network' | 'timeout' | 'unavailable' | 'unexpected'

export type SessionReadResult =
  | { kind: 'authenticated'; user: SessionUser }
  | { kind: 'anonymous' }
  | { kind: 'error'; reason: AuthFailure | 'invalid_response'; status?: number }
  | { kind: 'cancelled' }

export type LoginFailure = 'credentials' | 'rate_limited' | 'invalid_request' | 'forbidden' | AuthFailure

export type LoginResult =
  | { kind: 'ok' }
  | { kind: 'error'; reason: LoginFailure; status?: number; retryAfterSeconds?: number }
  | { kind: 'cancelled' }

export type LogoutFailure = 'forbidden' | AuthFailure

export type LogoutResult =
  | { kind: 'ok' }
  /** 401：服务端已不认这个会话，等同已经退出。 */
  | { kind: 'already_ended' }
  | { kind: 'error'; reason: LogoutFailure; status?: number }
  | { kind: 'cancelled' }

function parseUser(text: string): SessionUser | null {
  try {
    const data: unknown = JSON.parse(text)
    if (typeof data !== 'object' || data === null) return null
    const { id, login, role } = data as Record<string, unknown>
    if (typeof id !== 'number' || !Number.isSafeInteger(id)) return null
    if (typeof login !== 'string' || !login) return null
    if (typeof role !== 'string' || !role) return null
    if ('personal' in data) {
      const scope = data.personal
      if (role !== 'administrator' || !scope || typeof scope !== 'object') return null
      const { instance_id, stable_key } = scope as Record<string, unknown>
      if (
        typeof instance_id !== 'number' || !Number.isSafeInteger(instance_id) || instance_id <= 0 ||
        typeof stable_key !== 'string' || !stable_key.trim() || stable_key !== stable_key.trim()
      ) return null
      return { id, login, role, personal: { instance_id, stable_key } }
    }
    return { id, login, role }
  } catch {
    return null
  }
}

function failureForStatus(status: number): AuthFailure {
  return status === 503 ? 'unavailable' : 'unexpected'
}

function retryAfterSeconds(value: string | null): number | undefined {
  if (!value || !/^\d{1,5}$/.test(value.trim())) return undefined
  const seconds = Number(value)
  return seconds > 0 ? seconds : undefined
}

function transportFailure(error: unknown): { kind: 'cancelled' } | { kind: 'error'; reason: AuthFailure } {
  if (error instanceof TransportError) {
    if (error.failure === 'cancelled') return { kind: 'cancelled' }
    return { kind: 'error', reason: error.failure }
  }
  return { kind: 'error', reason: 'network' }
}

export async function readSession(options: AuthRequestOptions = {}): Promise<SessionReadResult> {
  try {
    const response = await sendIdentity(`${AUTH_BASE}/session`, {
      timeoutMs: options.timeoutMs ?? DEFAULT_AUTH_TIMEOUT_MS,
      signal: options.signal,
      fetchImpl: options.fetchImpl,
    })
    if (response.status === 401) return { kind: 'anonymous' }
    if (response.status === 200) {
      const user = parseUser(response.text)
      return user
        ? { kind: 'authenticated', user }
        : { kind: 'error', reason: 'invalid_response', status: 200 }
    }
    return { kind: 'error', reason: failureForStatus(response.status), status: response.status }
  } catch (error) {
    return transportFailure(error)
  }
}

export async function login(
  credentials: { login: string; password: string },
  options: AuthRequestOptions = {},
): Promise<LoginResult> {
  try {
    const response = await sendIdentity(`${AUTH_BASE}/login`, {
      method: 'POST',
      body: { login: credentials.login, password: credentials.password },
      timeoutMs: options.timeoutMs ?? DEFAULT_AUTH_TIMEOUT_MS,
      signal: options.signal,
      fetchImpl: options.fetchImpl,
    })
    if (response.status === 200) return { kind: 'ok' }
    if (response.status === 401) return { kind: 'error', reason: 'credentials', status: 401 }
    if (response.status === 429) {
      return {
        kind: 'error',
        reason: 'rate_limited',
        status: 429,
        retryAfterSeconds: retryAfterSeconds(response.retryAfter),
      }
    }
    if (response.status === 400) return { kind: 'error', reason: 'invalid_request', status: 400 }
    if (response.status === 403) return { kind: 'error', reason: 'forbidden', status: 403 }
    return { kind: 'error', reason: failureForStatus(response.status), status: response.status }
  } catch (error) {
    return transportFailure(error)
  }
}

export async function logout(options: AuthRequestOptions = {}): Promise<LogoutResult> {
  try {
    const response = await sendIdentity(`${AUTH_BASE}/logout`, {
      method: 'POST',
      timeoutMs: options.timeoutMs ?? DEFAULT_AUTH_TIMEOUT_MS,
      signal: options.signal,
      fetchImpl: options.fetchImpl,
    })
    if (response.status === 204) return { kind: 'ok' }
    if (response.status === 401) return { kind: 'already_ended' }
    if (response.status === 403) return { kind: 'error', reason: 'forbidden', status: 403 }
    return { kind: 'error', reason: failureForStatus(response.status), status: response.status }
  } catch (error) {
    return transportFailure(error)
  }
}

/** 供组合式函数注入的会话接口集合；测试用同样形状的桩替换。 */
export interface AuthApi {
  readSession: typeof readSession
  login: typeof login
  logout: typeof logout
}

export const authApi: AuthApi = { readSession, login, logout }
