import { flushPromises } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type {
  AuthApi,
  LoginResult,
  LogoutResult,
  SessionReadResult,
  SessionUser,
} from '@/api/auth'
import { reportUnauthorized, sessionEpoch } from '@/api/session-guard'
import { useSession } from './useSession'

const ADMIN: SessionUser = { id: 1, login: 'admin', role: 'administrator' }
const READER: SessionUser = { id: 2, login: 'viewer', role: 'reader' }

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

function makeApi() {
  return {
    readSession: vi.fn<AuthApi['readSession']>(async (): Promise<SessionReadResult> => ({ kind: 'anonymous' })),
    login: vi.fn<AuthApi['login']>(async (): Promise<LoginResult> => ({ kind: 'ok' })),
    logout: vi.fn<AuthApi['logout']>(async (): Promise<LogoutResult> => ({ kind: 'ok' })),
  }
}

function start(api: ReturnType<typeof makeApi>) {
  return useSession({ api: api as unknown as AuthApi })
}

async function signedIn(api = makeApi()) {
  api.readSession.mockResolvedValue({ kind: 'authenticated', user: ADMIN })
  const session = start(api)
  await flushPromises()
  return { api, session }
}

describe('useSession：首次查询', () => {
  it('创建后先进入检查中，不先假定已登录', () => {
    const api = makeApi()
    api.readSession.mockReturnValue(new Promise<SessionReadResult>(() => {}))
    const session = start(api)

    expect(session.state.value).toEqual({ phase: 'checking' })
    session.stop()
  })

  it('服务端返回身份：采用服务端的账号与角色，并进入新的会话代际', async () => {
    const before = sessionEpoch()
    const { session } = await signedIn()

    expect(session.state.value).toMatchObject({ phase: 'authenticated', user: ADMIN })
    expect((session.state.value as { epoch: number }).epoch).toBeGreaterThan(before)
    session.stop()
  })

  it('401：显示登录入口', async () => {
    const api = makeApi()
    const session = start(api)
    await flushPromises()

    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'initial' })
    session.stop()
  })

  it('503 与网络失败：既不是已登录也不是未登录，提供重试；重试成功后进入对应状态', async () => {
    const api = makeApi()
    api.readSession.mockResolvedValueOnce({ kind: 'error', reason: 'unavailable', status: 503 })
    const session = start(api)
    await flushPromises()
    expect(session.state.value).toEqual({ phase: 'unavailable', reason: 'unavailable', status: 503 })

    api.readSession.mockResolvedValueOnce({ kind: 'error', reason: 'network' })
    await session.refresh()
    expect(session.state.value).toMatchObject({ phase: 'unavailable', reason: 'network' })

    api.readSession.mockResolvedValueOnce({ kind: 'authenticated', user: ADMIN })
    await session.refresh()
    expect(session.state.value).toMatchObject({ phase: 'authenticated' })
    session.stop()
  })

  it('重试期间显示检查中，不保留旧的失败结论', async () => {
    const api = makeApi()
    api.readSession.mockResolvedValueOnce({ kind: 'error', reason: 'timeout' })
    const session = start(api)
    await flushPromises()
    const pending = deferred<SessionReadResult>()
    api.readSession.mockReturnValueOnce(pending.promise)

    const retry = session.refresh()
    expect(session.state.value).toEqual({ phase: 'checking' })
    pending.resolve({ kind: 'anonymous' })
    await retry
    expect(session.state.value).toMatchObject({ phase: 'anonymous' })
    session.stop()
  })
})

describe('useSession：登录', () => {
  it('登录成功后重读会话，角色以会话接口为准，不使用登录响应', async () => {
    const api = makeApi()
    const session = start(api)
    await flushPromises()
    api.readSession.mockResolvedValue({ kind: 'authenticated', user: READER })

    await session.signIn('viewer', 'correct horse battery')

    expect(api.login).toHaveBeenCalledTimes(1)
    expect(api.login.mock.calls[0]![0]).toEqual({
      login: 'viewer',
      password: 'correct horse battery',
    })
    // 登录之后又读了一次会话（首次 + 登录后）。
    expect(api.readSession).toHaveBeenCalledTimes(2)
    expect(session.state.value).toMatchObject({ phase: 'authenticated', user: READER })
    expect(session.loginStatus.value).toEqual({ phase: 'idle' })
    session.stop()
  })

  it('登录接受但读不到会话：不是已登录，提示登录未生效', async () => {
    const api = makeApi()
    const session = start(api)
    await flushPromises()

    await session.signIn('admin', 'x'.repeat(12))

    expect(session.state.value).toMatchObject({ phase: 'anonymous' })
    expect(session.loginStatus.value).toEqual({ phase: 'error', reason: 'session_not_established' })
    session.stop()
  })

  it('登录接受但会话读取失败：不猜测身份，进入“无法确认”并可重试读取', async () => {
    const api = makeApi()
    const session = start(api)
    await flushPromises()
    api.readSession.mockResolvedValueOnce({ kind: 'error', reason: 'network' })

    await session.signIn('admin', 'x'.repeat(12))
    expect(session.state.value).toMatchObject({ phase: 'unavailable', reason: 'network' })

    api.readSession.mockResolvedValueOnce({ kind: 'authenticated', user: ADMIN })
    await session.refresh()
    expect(session.state.value).toMatchObject({ phase: 'authenticated', user: ADMIN })
    session.stop()
  })

  it.each([
    [{ kind: 'error', reason: 'credentials', status: 401 }, 'credentials', undefined],
    [{ kind: 'error', reason: 'rate_limited', status: 429, retryAfterSeconds: 60 }, 'rate_limited', 60],
    [{ kind: 'error', reason: 'unavailable', status: 503 }, 'unavailable', undefined],
    [{ kind: 'error', reason: 'network' }, 'network', undefined],
  ] as [LoginResult, string, number | undefined][])(
    '登录失败 %j：凭据错误、限流、不可用、网络互相区分，且不进入已登录',
    async (result, reason, retryAfterSeconds) => {
      const api = makeApi()
      const session = start(api)
      await flushPromises()
      api.login.mockResolvedValueOnce(result)

      await session.signIn('admin', 'x'.repeat(12))

      expect(session.loginStatus.value).toEqual({ phase: 'error', reason, retryAfterSeconds })
      expect(session.state.value).toMatchObject({ phase: 'anonymous' })
      // 失败时不读取会话：只有启动时的那一次。
      expect(api.readSession).toHaveBeenCalledTimes(1)
      session.stop()
    },
  )

  it('登录中重复提交被忽略，只发一个登录请求', async () => {
    const api = makeApi()
    const session = start(api)
    await flushPromises()
    const pending = deferred<LoginResult>()
    api.login.mockReturnValueOnce(pending.promise)

    const first = session.signIn('admin', 'x'.repeat(12))
    const second = session.signIn('admin', 'x'.repeat(12))
    expect(session.loginStatus.value).toEqual({ phase: 'submitting' })
    pending.resolve({ kind: 'error', reason: 'credentials', status: 401 })
    await Promise.all([first, second])

    expect(api.login).toHaveBeenCalledTimes(1)
    session.stop()
  })

  it('已登录时不会再次登录；状态里不保存密码', async () => {
    const { api, session } = await signedIn()
    await session.signIn('admin', 'another-password')
    expect(api.login).not.toHaveBeenCalled()

    expect(JSON.stringify(session.state.value)).not.toContain('another-password')
    expect(JSON.stringify(session.loginStatus.value)).not.toContain('another-password')
    session.stop()
  })
})

describe('useSession：401 会话失效', () => {
  it('受保护请求的 401 让会话回到登录，并标明是失效', async () => {
    const { session } = await signedIn()
    const epoch = sessionEpoch()

    reportUnauthorized(epoch)

    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'expired' })
    expect(sessionEpoch()).toBeGreaterThan(epoch)
    session.stop()
  })

  it('属于旧代际的 401 不影响当前会话', async () => {
    const { session } = await signedIn()
    const stale = sessionEpoch() - 1

    reportUnauthorized(stale)

    expect(session.state.value).toMatchObject({ phase: 'authenticated' })
    session.stop()
  })

  it('失效后重新登录得到新的代际', async () => {
    const { api, session } = await signedIn()
    const firstEpoch = (session.state.value as { epoch: number }).epoch
    reportUnauthorized(sessionEpoch())

    api.readSession.mockResolvedValue({ kind: 'authenticated', user: ADMIN })
    await session.signIn('admin', 'x'.repeat(12))

    const second = session.state.value as { phase: string; epoch: number }
    expect(second.phase).toBe('authenticated')
    expect(second.epoch).toBeGreaterThan(firstEpoch)
    session.stop()
  })
})

describe('useSession：退出', () => {
  it('204：先清理前端再确认，确认后回到登录入口并标明已退出', async () => {
    const { api, session } = await signedIn()
    const epoch = sessionEpoch()
    const pending = deferred<LogoutResult>()
    api.logout.mockReturnValueOnce(pending.promise)

    const done = session.signOut()
    // 服务端确认之前：受保护页面已卸载（不再是 authenticated），代际已结束。
    expect(session.state.value).toEqual({ phase: 'signing_out' })
    expect(sessionEpoch()).toBeGreaterThan(epoch)
    pending.resolve({ kind: 'ok' })
    await done

    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'signed_out' })
    session.stop()
  })

  it('401：服务端已不认这个会话，视为已退出', async () => {
    const { api, session } = await signedIn()
    api.logout.mockResolvedValueOnce({ kind: 'already_ended' })

    await session.signOut()

    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'signed_out' })
    session.stop()
  })

  it('网络失败：不显示已退出，标明服务端退出未确认；重试成功后才算退出', async () => {
    const { api, session } = await signedIn()
    api.logout.mockResolvedValueOnce({ kind: 'error', reason: 'network' })

    await session.signOut()
    expect(session.state.value).toEqual({ phase: 'logout_unconfirmed', reason: 'network' })

    api.logout.mockResolvedValueOnce({ kind: 'ok' })
    await session.signOut()
    expect(api.logout).toHaveBeenCalledTimes(2)
    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'signed_out' })
    session.stop()
  })

  it('退出未确认后可以重新检查：服务端会话仍有效就回到已登录', async () => {
    const { api, session } = await signedIn()
    api.logout.mockResolvedValueOnce({ kind: 'error', reason: 'unavailable', status: 503 })
    await session.signOut()
    const epoch = sessionEpoch()

    api.readSession.mockResolvedValue({ kind: 'authenticated', user: ADMIN })
    await session.refresh()

    const state = session.state.value as { phase: string; epoch: number }
    expect(state.phase).toBe('authenticated')
    // 新的代际：受保护页面会重新创建并重新取数据。
    expect(state.epoch).toBeGreaterThan(epoch)
    session.stop()
  })

  it('退出中重复点击只发一个退出请求', async () => {
    const { api, session } = await signedIn()
    const pending = deferred<LogoutResult>()
    api.logout.mockReturnValueOnce(pending.promise)

    const first = session.signOut()
    const second = session.signOut()
    pending.resolve({ kind: 'ok' })
    await Promise.all([first, second])

    expect(api.logout).toHaveBeenCalledTimes(1)
    session.stop()
  })

  it('退出后迟来的旧会话读取结果不会把已退出的页面重新登录', async () => {
    const api = makeApi()
    const late = deferred<SessionReadResult>()
    api.readSession.mockReturnValueOnce(late.promise)
    const session = start(api)
    // 启动查询仍在途时，用户在另一处已有会话并完成了登录与退出。
    api.readSession.mockResolvedValueOnce({ kind: 'authenticated', user: ADMIN })
    await session.refresh()
    expect(session.state.value).toMatchObject({ phase: 'authenticated' })
    await session.signOut()
    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'signed_out' })

    late.resolve({ kind: 'authenticated', user: ADMIN })
    await flushPromises()

    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'signed_out' })
    session.stop()
  })

  it('退出后迟来的受保护 401 不会改写“已退出”的状态', async () => {
    const { session } = await signedIn()
    const oldEpoch = sessionEpoch()
    await session.signOut()

    reportUnauthorized(oldEpoch)

    expect(session.state.value).toEqual({ phase: 'anonymous', reason: 'signed_out' })
    session.stop()
  })
})
