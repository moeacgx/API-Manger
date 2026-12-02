import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import App from '@/App.vue'
import {
  AccessApiError,
  type AccessApi,
  type CredentialMeta,
  type CredentialReceipt,
  type CredentialReference,
  type SetupReceipt,
  type SetupSnapshot,
} from '@/api/access'
import SetupPage from './SetupPage.vue'

// 真实组件 + 注入的接口桩：不启浏览器、数据库或任何服务。
// 授权与权限判断始终由服务端给出，这里只验证页面发出的请求与对结果的处理。

const SECRET = 'synthetic-input-value'
const EMPTY: SetupSnapshot = { users: [], instances: [], targets: [], grants: [] }
const SNAP: SetupSnapshot = {
  users: [{ id: 1, login: 'admin', role: 'administrator', enabled: true, version: 3 }],
  instances: [
    { id: 7, stable_key: 'instance-7', display_name: '同名实例', enabled: true, version: 1 },
    { id: 8, stable_key: null, display_name: '同名实例', enabled: true, version: 2 },
  ],
  targets: [{ id: 11, instance_id: 7, enabled: true, version: 1 }],
  grants: [],
}
const RECEIPT: SetupReceipt = { operation_id: 1, object_kind: 'instance', object_id: 9, version: 1, stable_key: 'instance-9', target_id: null }
const REF: CredentialReference = { id: 5, purpose: 'upstream_admin', scope: { instance_id: 7, upstream_target_id: 11 }, version: 2 }
const CRED_RECEIPT: CredentialReceipt = { operation_id: 4, reference: { ...REF, version: 3 } }
const meta = (status: CredentialMeta['status'], write: CredentialMeta['write_status']): CredentialMeta => ({
  status,
  reference: status === 'empty' ? null : REF,
  write_status: write,
})

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

function makeApi(snapshot: SetupSnapshot = SNAP) {
  return {
    fetchSetup: vi.fn<AccessApi['fetchSetup']>(async () => snapshot),
    runSetupCommand: vi.fn<AccessApi['runSetupCommand']>(async () => RECEIPT),
    fetchCredential: vi.fn<AccessApi['fetchCredential']>(async () => meta('empty', 'enabled')),
    writeCredential: vi.fn<AccessApi['writeCredential']>(async () => CRED_RECEIPT),
  }
}

let wrappers: VueWrapper[] = []

async function settle() {
  for (let i = 0; i < 6; i++) await flushPromises()
}

async function mountPage(api: ReturnType<typeof makeApi>) {
  const wrapper = mount(SetupPage, { props: { api: api as unknown as AccessApi }, attachTo: document.body })
  wrappers.push(wrapper)
  await settle()
  return wrapper
}

function button(text: string): HTMLButtonElement {
  const found = Array.from(document.body.querySelectorAll('button')).find((b) => b.textContent?.trim() === text)
  if (!found) throw new Error(`找不到按钮：${text}`)
  return found as HTMLButtonElement
}

function hasButton(text: string): boolean {
  return Array.from(document.body.querySelectorAll('button')).some((b) => b.textContent?.trim() === text)
}

async function openTab(text: string) {
  const tab = Array.from(document.body.querySelectorAll<HTMLElement>('[role=tab]')).find((el) => el.textContent?.trim() === text)!
  tab.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, button: 0 }))
  await settle()
}

function field(id: string): HTMLInputElement {
  return document.querySelector<HTMLInputElement>(`#${id}`)!
}

async function type(id: string, value: string) {
  const input = field(id)
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}

async function choose(id: string, value: string) {
  const select = document.querySelector<HTMLSelectElement>(`#${id}`)!
  select.value = value
  select.dispatchEvent(new Event('change', { bubbles: true }))
  await settle()
}

function submit(formChild: string) {
  field(formChild).closest('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
}

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('实例与目标', () => {
  it('空库：先给出登记第一个实例的引导；提交后发出版本 0 的 create_instance，成功后重新读取', async () => {
    const api = makeApi(EMPTY)
    await mountPage(api)
    expect(document.body.textContent).toContain('还没有实例')

    await type('setup-instance-name', '  首个实例  ')
    submit('setup-instance-name')
    await settle()

    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    expect(api.runSetupCommand.mock.calls[0]![0]).toEqual({ command: 'create_instance', expected_version: 0, display_name: '首个实例' })
    expect(api.fetchSetup).toHaveBeenCalledTimes(2)
    expect(field('setup-instance-name').value).toBe('')
  })

  it('名称为空：不发请求，焦点回到名称框并标出错误', async () => {
    const api = makeApi(EMPTY)
    await mountPage(api)
    submit('setup-instance-name')
    await settle()
    expect(api.runSetupCommand).not.toHaveBeenCalled()
    expect(field('setup-instance-name').getAttribute('aria-invalid')).toBe('true')
    expect(document.activeElement).toBe(field('setup-instance-name'))
  })

  it('同名实例：靠服务端 ID 与稳定键辨认，并标出“同名”；停用走确认对话框，不是原生弹窗', async () => {
    const api = makeApi()
    const dialog = vi.spyOn(window, 'confirm')
    await mountPage(api)
    const text = document.body.textContent ?? ''
    expect(text).toContain('ID 7 · 稳定键 instance-7 · 版本 1')
    expect(text).toContain('ID 8 · 稳定键 未映射 · 版本 2')
    expect(text.match(/同名，按 ID 辨认/g)).toHaveLength(2)

    button('停用').click()
    await settle()
    expect(document.body.textContent).toContain('停用这个实例？')
    expect(api.runSetupCommand).not.toHaveBeenCalled()
    button('停用实例').click()
    await settle()
    expect(api.runSetupCommand.mock.calls[0]![0]).toEqual({ command: 'update_instance', expected_version: 1, instance_id: 7, enabled: false })
    expect(dialog).not.toHaveBeenCalled()
  })

  it('登记目标：带所属实例的版本', async () => {
    const api = makeApi()
    await mountPage(api)
    document.querySelector<HTMLButtonElement>('[aria-label="为实例 ID 8 登记目标"]')!.click()
    await settle()
    expect(api.runSetupCommand.mock.calls[0]![0]).toEqual({ command: 'create_target', expected_version: 2, instance_id: 8 })
  })
})

describe('失败与重新确认', () => {
  it('403：原地说明权限不足，不展示旧数据，页面不跳走', async () => {
    const api = makeApi()
    api.fetchSetup.mockRejectedValueOnce(new AccessApiError('forbidden', 403))
    await mountPage(api)
    expect(document.body.textContent).toContain('没有执行这个操作的权限')
    expect(document.body.textContent).not.toContain('同名实例')
    expect(document.querySelector('[role=tab]')).toBeNull()
  })

  it('409：保留可复核的输入，要求重新读取；重新读取之前所有写入口都被锁住，绝不自动重试', async () => {
    const api = makeApi(EMPTY)
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('stale_version', 409))
    await mountPage(api)
    await type('setup-instance-name', '待复核实例')
    submit('setup-instance-name')
    await settle()

    expect(document.body.textContent).toContain('数据已被更新，这次修改没有生效')
    expect(field('setup-instance-name').value).toBe('待复核实例')
    expect(button('登记实例').disabled).toBe(true)
    submit('setup-instance-name')
    await settle()
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)

    button('重新读取当前状态').click()
    await settle()
    expect(api.fetchSetup).toHaveBeenCalledTimes(2)
    expect(button('登记实例').disabled).toBe(false)
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    expect(document.body.textContent).not.toContain('数据已被更新')
  })

  it('最后管理员保护：给出专门文案，不要求重新读取', async () => {
    const api = makeApi()
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('last_administrator', 409))
    await mountPage(api)
    await openTab('人员与授权')
    button('停用').click()
    await settle()
    button('停用人员').click()
    await settle()

    expect(api.runSetupCommand.mock.calls[0]![0]).toMatchObject({ command: 'update_user', user_id: 1, enabled: false, expected_version: 3 })
    expect(document.body.textContent).toContain('必须保留一位安装管理员')
    expect(hasButton('重新读取当前状态')).toBe(false)
  })

  it('结果不确定（网络）：提示可能已生效，先重新读取，不自动重发', async () => {
    const api = makeApi(EMPTY)
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('network'))
    await mountPage(api)
    await type('setup-instance-name', '实例')
    submit('setup-instance-name')
    await settle()
    expect(document.body.textContent).toContain('可能没有到达后端，也可能已经被处理')
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    expect(hasButton('重新读取当前状态')).toBe(true)
  })

  it('重复提交：处理中的第二次提交不发请求', async () => {
    const api = makeApi(EMPTY)
    const pending = deferred<SetupReceipt>()
    api.runSetupCommand.mockReturnValueOnce(pending.promise)
    await mountPage(api)
    await type('setup-instance-name', '实例')
    submit('setup-instance-name')
    await settle()
    submit('setup-instance-name')
    await settle()
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    expect(button('登记实例').disabled).toBe(true)
    pending.resolve(RECEIPT)
    await settle()
  })
})

describe('人员与授权', () => {
  it('创建人员：请求未完成时密码框已经清空；密码不进状态、存储或控制台', async () => {
    const api = makeApi()
    const pending = deferred<SetupReceipt>()
    api.runSetupCommand.mockReturnValueOnce(pending.promise)
    const setItem = vi.spyOn(Storage.prototype, 'setItem')
    const logs = [vi.spyOn(console, 'log'), vi.spyOn(console, 'error'), vi.spyOn(console, 'warn')]
    await mountPage(api)
    await openTab('人员与授权')
    await type('setup-user-login', 'ops')
    await type('setup-user-secret', SECRET)
    submit('setup-user-login')
    await nextTick()

    expect(field('setup-user-secret').value).toBe('')
    expect(api.runSetupCommand.mock.calls[0]![0]).toEqual({
      command: 'create_user',
      expected_version: 0,
      login: 'ops',
      password: SECRET,
      role: 'reader',
    })
    expect(document.body.innerHTML).not.toContain(SECRET)
    pending.resolve({ ...RECEIPT, object_kind: 'user' })
    await settle()
    expect(setItem).not.toHaveBeenCalled()
    for (const spy of logs) expect(JSON.stringify(spy.mock.calls)).not.toContain(SECRET)
  })

  it('创建人员失败：密码仍是空的，需要重新输入', async () => {
    const api = makeApi()
    api.runSetupCommand.mockRejectedValueOnce(new AccessApiError('invalid_request', 400))
    await mountPage(api)
    await openTab('人员与授权')
    await type('setup-user-login', 'ops')
    await type('setup-user-secret', SECRET)
    submit('setup-user-login')
    await settle()
    expect(field('setup-user-secret').value).toBe('')
    expect(document.body.textContent).toContain('提交的内容不被接受')
    expect(document.body.innerHTML).not.toContain(SECRET)
  })

  it('实例授权：版本取自被授权人员；用途授权下游不带目标、上游必须选目标', async () => {
    const api = makeApi()
    await mountPage(api)
    await openTab('人员与授权')
    await choose('setup-grant-user', '1')
    await choose('setup-grant-instance', '7')
    button('授予权限').click()
    await settle()
    expect(api.runSetupCommand.mock.calls[0]![0]).toEqual({
      command: 'instance_grant',
      expected_version: 3,
      user_id: 1,
      instance_id: 7,
      permission: 'read',
      granted: true,
    })

    expect(button('授予用途').disabled).toBe(true)
    await choose('setup-grant-target', '11')
    button('授予用途').click()
    await settle()
    expect(api.runSetupCommand.mock.calls[1]![0]).toMatchObject({ command: 'credential_grant', expected_version: 3, target_id: 11, purpose: 'upstream_admin', granted: true })

    await choose('setup-grant-purpose', 'downstream_admin')
    expect(document.querySelector('#setup-grant-target')).toBeNull()
    expect(button('授予用途').disabled).toBe(false)
    button('授予用途').click()
    await settle()
    expect(api.runSetupCommand.mock.calls[2]![0]).toMatchObject({ target_id: null, purpose: 'downstream_admin' })
  })

  it('撤回授权走确认对话框；对已停用的对象仍可撤回', async () => {
    const snapshot: SetupSnapshot = {
      ...SNAP,
      instances: [{ id: 7, stable_key: 'instance-7', display_name: '已停用实例', enabled: false, version: 4 }],
      grants: [{ user_id: 1, instance_id: 7, target_id: null, capability: 'configure' }],
    }
    const api = makeApi(snapshot)
    await mountPage(api)
    await openTab('人员与授权')
    await choose('setup-grant-user', '1')
    button('撤回').click()
    await settle()
    expect(document.body.textContent).toContain('撤回这项授权？')
    expect(api.runSetupCommand).not.toHaveBeenCalled()
    button('撤回授权').click()
    await settle()
    expect(api.runSetupCommand.mock.calls[0]![0]).toEqual({
      command: 'instance_grant',
      expected_version: 3,
      user_id: 1,
      instance_id: 7,
      permission: 'configure',
      granted: false,
    })
  })
})

describe('凭据', () => {
  async function pick(api: ReturnType<typeof makeApi>, purpose = 'upstream_admin') {
    await mountPage(api)
    await openTab('凭据')
    await choose('setup-cred-instance', '7')
    if (purpose !== 'downstream_admin') await choose('setup-cred-target', '11')
    else await choose('setup-cred-purpose', purpose)
  }

  it('验证器未启用：只显示状态，输入与录入被禁用，不发写请求', async () => {
    const api = makeApi()
    api.fetchCredential.mockResolvedValue(meta('empty', 'validator_unconfigured'))
    await pick(api)
    expect(api.fetchCredential.mock.calls.at(-1)![0]).toEqual({ instance_id: 7, target_id: 11, purpose: 'upstream_admin' })
    expect(document.body.textContent).toContain('待配置')
    expect(document.body.textContent).toContain('验证器未启用：不能录入或轮换')
    expect(field('setup-cred-candidate').disabled).toBe(true)
    expect(button('录入').disabled).toBe(true)
    expect(api.writeCredential).not.toHaveBeenCalled()
  })

  it('验证器未启用但已有引用：禁止轮换，仍可撤销；撤销经确认后带当前引用与版本', async () => {
    const api = makeApi()
    api.fetchCredential.mockResolvedValueOnce(meta('present', 'validator_unconfigured'))
    await pick(api)
    expect(document.body.textContent).toContain('已有引用仍可撤销')
    expect(button('轮换').disabled).toBe(true)
    expect(button('撤销').disabled).toBe(false)

    button('撤销').click()
    await settle()
    expect(document.body.textContent).toContain('撤销这个凭据？')
    expect(api.writeCredential).not.toHaveBeenCalled()
    button('撤销凭据').click()
    await settle()
    expect(api.writeCredential.mock.calls[0]![0]).toEqual({ command: 'revoke', reference: REF, expected_version: 2 })
  })

  it('撤销墓碑：显示已撤销与版本；只能用当前引用轮换恢复，不能撤销或重新录入', async () => {
    const api = makeApi()
    api.fetchCredential.mockResolvedValueOnce(meta('revoked', 'enabled'))
    await pick(api)
    expect(document.body.textContent).toContain('已撤销')
    expect(document.body.textContent).toContain('引用 ID 5 · 版本 2')
    expect(button('撤销').disabled).toBe(true)
    await type('setup-cred-candidate', SECRET)
    submit('setup-cred-candidate')
    await settle()
    expect(api.writeCredential.mock.calls[0]![0]).toEqual({ command: 'rotate', reference: REF, expected_version: 2, candidate: SECRET })
  })

  it('录入：请求未完成时候选框已经清空，页面不含候选，不写存储', async () => {
    const api = makeApi()
    const pending = deferred<CredentialReceipt>()
    api.writeCredential.mockReturnValueOnce(pending.promise)
    const setItem = vi.spyOn(Storage.prototype, 'setItem')
    await pick(api)
    await type('setup-cred-candidate', SECRET)
    submit('setup-cred-candidate')
    await nextTick()

    expect(field('setup-cred-candidate').value).toBe('')
    expect(api.writeCredential.mock.calls[0]![0]).toMatchObject({ command: 'create', purpose: 'upstream_admin', expected_version: 0, candidate: SECRET })
    expect(document.body.innerHTML).not.toContain(SECRET)
    pending.resolve(CRED_RECEIPT)
    await settle()
    expect(setItem).not.toHaveBeenCalled()
  })

  it('轮换失败：现有引用与状态不变，错误获得焦点，候选已清空，重新读取之前不能再写', async () => {
    const api = makeApi()
    api.fetchCredential.mockResolvedValue(meta('present', 'enabled'))
    api.writeCredential.mockRejectedValueOnce(new AccessApiError('rejected', 422, 12))
    await pick(api)
    await type('setup-cred-candidate', SECRET)
    submit('setup-cred-candidate')
    await settle()

    expect(document.body.textContent).toContain('候选没有通过验证')
    expect(document.body.textContent).toContain('引用 ID 5 · 版本 2')
    expect(document.body.textContent).toContain('已存在')
    expect(field('setup-cred-candidate').value).toBe('')
    expect(field('setup-cred-candidate').disabled).toBe(true)
    expect(document.body.innerHTML).not.toContain(SECRET)

    button('重新读取当前状态').click()
    await settle()
    expect(field('setup-cred-candidate').disabled).toBe(false)
    expect(api.writeCredential).toHaveBeenCalledTimes(1)
  })

  it('下游用途不带上游目标', async () => {
    const api = makeApi()
    await pick(api, 'downstream_admin')
    expect(document.querySelector('#setup-cred-target')).toBeNull()
    expect(api.fetchCredential.mock.calls.at(-1)![0]).toEqual({ instance_id: 7, target_id: null, purpose: 'downstream_admin' })
  })

  it('切换用途后：旧槽位迟到的读取响应不覆盖当前页面', async () => {
    const api = makeApi()
    const oldRead = deferred<CredentialMeta>()
    api.fetchCredential.mockReturnValueOnce(oldRead.promise)
    await mountPage(api)
    await openTab('凭据')
    await choose('setup-cred-instance', '7')
    await choose('setup-cred-target', '11')
    api.fetchCredential.mockResolvedValueOnce(meta('empty', 'validator_unconfigured'))
    await choose('setup-cred-purpose', 'downstream_admin')

    oldRead.resolve(meta('present', 'enabled'))
    await settle()
    expect(document.body.textContent).toContain('待配置')
    expect(document.body.textContent).not.toContain('引用 ID 5')
  })
})

describe('入口与会话（真实 App）', () => {
  function stubApp(role: string, setup: () => Response) {
    const calls: { path: string; headers: Headers }[] = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const path = String(input)
        calls.push({ path, headers: new Headers(init?.headers) })
        if (path === '/api/v1/health/ready') return new Response(JSON.stringify({ status: 'ready' }), { status: 200 })
        if (path === '/api/v1/auth/session') return new Response(JSON.stringify({ id: 1, login: 'admin', role }), { status: 200 })
        if (path === '/api/v1/access/setup') return setup()
        return new Response('{}', { status: 404 })
      }),
    )
    return calls
  }
  const okSetup = () => new Response(JSON.stringify(SNAP), { status: 200 })

  async function mountApp() {
    const wrapper = mount(App, { attachTo: document.body })
    wrappers.push(wrapper)
    await settle()
  }

  it('管理员看到「设置」入口；打开后用同源 cookie 读取快照，不带 Authorization', async () => {
    const calls = stubApp('administrator', okSetup)
    await mountApp()
    expect(calls.some((call) => call.path === '/api/v1/access/setup')).toBe(false)
    button('设置').click()
    await settle()
    const read = calls.find((call) => call.path === '/api/v1/access/setup')!
    expect(read.headers.has('Authorization')).toBe(false)
    expect(document.querySelector('h1')?.textContent).toBe('设置')
    expect(document.body.textContent).toContain('ID 7 · 稳定键 instance-7')
  })

  it('非管理员角色不显示入口（仅辅助）：页面里也没有设置请求', async () => {
    const calls = stubApp('reader', okSetup)
    await mountApp()
    expect(hasButton('设置')).toBe(false)
    expect(calls.some((call) => call.path.startsWith('/api/v1/access'))).toBe(false)
  })

  it('服务端 403：原地说明，会话保留，不回登录', async () => {
    stubApp('administrator', () => new Response(JSON.stringify({ status: 'forbidden' }), { status: 403 }))
    await mountApp()
    button('设置').click()
    await settle()
    expect(document.body.textContent).toContain('没有执行这个操作的权限')
    expect(hasButton('退出登录')).toBe(true)
    expect(document.querySelector('#login-account')).toBeNull()
  })

  it('服务端 401：清理设置页并回到登录，不留旧数据', async () => {
    stubApp('administrator', () => new Response(JSON.stringify({ status: 'unauthenticated' }), { status: 401 }))
    await mountApp()
    button('设置').click()
    await settle()
    expect(document.querySelector('h1')?.textContent).toBe('登录 API-Manger')
    expect(document.body.textContent).toContain('登录已失效')
    expect(document.body.textContent).not.toContain('同名实例')
  })
})

describe('写入回执与读取失败时的写入门禁', () => {
  async function failRefresh(api: ReturnType<typeof makeApi>, times = 1) {
    for (let i = 0; i < times; i++) api.fetchSetup.mockRejectedValueOnce(new AccessApiError('unavailable', 503))
  }

  it('成功写入后刷新 503：保留已写入回执，按钮锁住，再次提交不发请求', async () => {
    const api = makeApi(EMPTY)
    await mountPage(api)
    await type('setup-instance-name', '首个实例')
    await failRefresh(api)
    submit('setup-instance-name')
    await settle()

    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    const text = document.body.textContent ?? ''
    expect(text).toContain('已写入')
    expect(text).toContain('操作号 1')
    expect(text).toContain('instance-9')
    expect(text).toContain('列表暂未更新')

    expect(button('登记实例').disabled).toBe(true)
    submit('setup-instance-name')
    await settle()
    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
  })

  it('重新读取成功后回执清除、写入口恢复；下一条独立操作正常发出且没有自动重发', async () => {
    const api = makeApi(EMPTY)
    await mountPage(api)
    await type('setup-instance-name', '首个实例')
    await failRefresh(api)
    submit('setup-instance-name')
    await settle()
    expect(document.body.textContent).toContain('已写入')

    button('重新读取当前状态').click()
    await settle()
    expect(document.body.textContent).not.toContain('已写入')
    expect(button('登记实例').disabled).toBe(false)

    await type('setup-instance-name', '第二个实例')
    submit('setup-instance-name')
    await settle()
    expect(api.runSetupCommand).toHaveBeenCalledTimes(2)
    expect(api.runSetupCommand.mock.calls[1]![0]).toEqual({ command: 'create_instance', expected_version: 0, display_name: '第二个实例' })
  })

  it('一次正常创建：刷新成功时回执不残留，列表采用服务端结果', async () => {
    const api = makeApi(EMPTY)
    await mountPage(api)
    await type('setup-instance-name', '首个实例')
    submit('setup-instance-name')
    await settle()

    expect(api.runSetupCommand).toHaveBeenCalledTimes(1)
    expect(document.body.textContent).not.toContain('已写入')
    expect(document.body.textContent).toContain('还没有实例')
  })

  it('读取失败：旧快照只读可见并标注不是最新，所有写入口禁用', async () => {
    const api = makeApi()
    await mountPage(api)
    await failRefresh(api)
    button('重新读取').click()
    await settle()

    expect(document.body.textContent).toContain('同名实例')
    expect(document.body.textContent).toContain('不是最新')
    expect(button('登记实例').disabled).toBe(true)
    expect(document.querySelector<HTMLButtonElement>('[aria-label="为实例 ID 7 登记目标"]')!.disabled).toBe(true)
    submit('setup-instance-name')
    await settle()
    expect(api.runSetupCommand).not.toHaveBeenCalled()
  })

  it('切页后不保留上一次写入回执', async () => {
    const api = makeApi(EMPTY)
    await mountPage(api)
    await type('setup-instance-name', '首个实例')
    await failRefresh(api)
    submit('setup-instance-name')
    await settle()
    expect(document.body.textContent).toContain('已写入')

    await openTab('人员与授权')
    expect(document.body.textContent).not.toContain('已写入')
  })
})
