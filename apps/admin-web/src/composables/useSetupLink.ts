import { onScopeDispose, ref } from 'vue'
import { sendIdentity } from '@/api/http'

import { consumeFragment, takeFragment } from '@/lib/setup-fragment'

export function useSetupLink(refresh: () => Promise<void>) {
  // Only the closure holds the fragment. Never expose it to Vue props, events or storage.
  let token = consumeFragment()
  const active = ref(token !== null)
  const checking = ref(true)
  const blocked = ref('')
  const error = ref('')
  const busy = ref(false)
  const invalid = '初始化链接无效或已过期。请向部署者索取新链接。'
  const controller = new AbortController()
  onScopeDispose(() => {
    window.removeEventListener('hashchange', opened)
    token = null
    controller.abort()
  })

  async function request(fields?: { login: string; password: string; confirmation: string }) {
    if (!token) return 401
    try {
      const response = await sendIdentity(fields ? '/api/v1/auth/setup' : '/api/v1/auth/setup/check', {
        method: 'POST', body: { token, ...fields }, timeoutMs: 15000, signal: controller.signal,
        fetchImpl: (url, options) => fetch(url, { ...options, redirect: 'error', mode: 'same-origin' }),
      })
      return response.status
    } catch {
      return 0
    }
  }

  function reject(status: number) {
    token = null
    if (status === 409) blocked.value = '管理员已创建，初始化入口已关闭。请使用已有账号登录。'
    else if ([401, 403, 404, 405].includes(status)) blocked.value = invalid
    else blocked.value = '暂时无法确认初始化状态。请重新打开原链接，或尝试登录。'
  }

  async function check() {
    const pending = token
    const status = await request()
    if (pending !== token) return
    if (status !== 204) reject(status)
    checking.value = false
  }
  if (active.value) void check()

  function opened() {
    const next = takeFragment()
    if (next === null || busy.value || next === token) return
    token = next
    error.value = blocked.value = ''
    active.value = checking.value = true
    void check()
  }
  window.addEventListener('hashchange', opened)

  function finish() {
    token = null
    active.value = false
    void refresh()
  }

  async function create(login: string, secret: string, confirmation: string) {
    if (busy.value || !token || checking.value) return
    busy.value = true
    error.value = ''
    const status = await request({ login, password: secret, confirmation })
    if (status === 200) finish()
    else if (status === 400) error.value = '请检查账号格式和密码长度，重新输入两次密码。'
    else if (status === 429) error.value = '当前请求较多，请稍后重试。'
    else reject(status)
    busy.value = false
  }

  return { active, checking, blocked, error, busy, create, finish }
}
