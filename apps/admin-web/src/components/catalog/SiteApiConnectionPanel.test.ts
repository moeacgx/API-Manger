import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  SiteConnectionApiError,
  type SiteConnection,
  type SiteConnectionApi,
} from '@/api/site-api-connection'
import SiteApiConnectionPanel from './SiteApiConnectionPanel.vue'

// 「API 连接」页签：只读页签打开时的连接；显式测试后才能保存；
// 冲突、撤权与未知结果分别处理，迟到结果绝不写回界面。

afterEach(() => {
  document.body.innerHTML = ''
})

function connection(overrides: Partial<SiteConnection> = {}): SiteConnection {
  return {
    site_id: 's1',
    version: 3,
    platform: 'sub2api',
    availability: 'available',
    methods: [{ kind: 'account', account_field: 'username' }],
    connection: {
      api_base_url: 'https://api.example.org',
      method: 'account',
      verified_at: '2026-12-06T00:00:00Z',
    },
    ...overrides,
  }
}

function makeApi(overrides: Partial<SiteConnectionApi> = {}): SiteConnectionApi {
  return {
    fetchConnection: vi.fn(async () => connection()),
    testConnection: vi.fn(async (siteId, draft) => ({
      site_id: siteId,
      version: draft.expected_version,
      api_base_url: draft.api_base_url,
      method: draft.method,
      proof: 'proof-1',
      expires_at: '2099-01-01T00:00:00Z',
    })),
    saveConnection: vi.fn(async (siteId, input) =>
      connection({
        site_id: siteId,
        version: input.expected_version + 1,
        connection: {
          api_base_url: input.api_base_url,
          method: input.method,
          verified_at: '2026-12-06T00:05:00Z',
        },
      }),
    ),
    ...overrides,
  }
}

async function mountPanel(api: SiteConnectionApi, siteId = 's1') {
  const wrapper = mount(SiteApiConnectionPanel, {
    props: { siteId, api },
    attachTo: document.body,
  })
  await flushPromises()
  return wrapper
}

function text(): string {
  return document.body.textContent ?? ''
}

function input(id: string): HTMLInputElement {
  const element = document.getElementById(id) as HTMLInputElement | null
  if (!element) throw new Error(`找不到输入框 ${id}`)
  return element
}

function button(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll<HTMLButtonElement>('button')].find((element) =>
    (element.textContent ?? '').includes(label),
  )
  if (!found) throw new Error(`找不到按钮 ${label}`)
  return found
}

async function type(id: string, value: string) {
  const element = input(id)
  element.value = value
  element.dispatchEvent(new Event('input'))
  await flushPromises()
}

async function chooseMethod(value: string) {
  const element = document.getElementById('site-connection-method') as HTMLSelectElement
  element.value = value
  element.dispatchEvent(new Event('change'))
  await flushPromises()
}

async function testConnection() {
  button('测试连接').click()
  await flushPromises()
}

async function saveConnection() {
  button('保存连接').click()
  await flushPromises()
}

describe('API 连接页签：读取与当前状态', () => {
  it('页签打开时只陈述保存配置，不宣称作业已采用连接', async () => {
    const api = makeApi()
    await mountPanel(api)

    expect(api.fetchConnection).toHaveBeenCalledWith('s1', expect.anything())
    expect(text()).toContain('Sub2API')
    expect(text()).toContain('已保存连接')
    expect(text()).not.toContain('生效连接')
    expect(text()).toContain('现有作业不会因此自动改用新连接')
    expect(text()).toContain('https://api.example.org')
    expect(text()).toContain('账号登录')
  })

  it('没有已保存连接时显示「尚未保存连接」，不预填演示地址或凭据', async () => {
    const api = makeApi({
      fetchConnection: vi.fn(async () => connection({ version: 0, connection: null })),
    })
    await mountPanel(api)

    expect(text()).toContain('尚未保存连接')
    expect(input('site-connection-address').value).toBe('')
    expect(input('site-connection-secret').value).toBe('')
    expect(button('测试连接').disabled).toBe(true)
    expect(button('保存连接').disabled).toBe(true)
  })

  it('部署未登记时禁止测试与写入，但保留旧配置供核对', async () => {
    const api = makeApi({
      fetchConnection: vi.fn(async () => connection({ availability: 'unconfigured' })),
    })
    await mountPanel(api)

    expect(text()).toContain('此站点尚未开放 API 连接配置')
    expect(text()).toContain('https://api.example.org')
    expect(button('测试连接').disabled).toBe(true)
    expect(button('保存连接').disabled).toBe(true)
    expect(input('site-connection-address').disabled).toBe(true)
    expect(input('site-connection-secret').disabled).toBe(true)
  })

  it('初始读取失败时说明原因，重试后恢复', async () => {
    const fetchConnection = vi
      .fn()
      .mockRejectedValueOnce(new SiteConnectionApiError('failed', 500))
      .mockResolvedValueOnce(connection())
    await mountPanel(makeApi({ fetchConnection }))

    expect(text()).toContain('后端返回了错误')
    button('重新读取').click()
    await flushPromises()

    expect(text()).toContain('已保存连接')
    expect(fetchConnection).toHaveBeenCalledTimes(2)
  })
})

describe('API 连接页签：测试', () => {
  it('测试被拒后重填凭据仍禁用，重新读取失败也不解除门禁，读取成功才恢复', async () => {
    const api = makeApi({
      fetchConnection: vi.fn().mockResolvedValueOnce(connection())
        .mockRejectedValueOnce(new SiteConnectionApiError('forbidden', 403))
        .mockResolvedValue(connection()),
      testConnection: vi.fn().mockRejectedValue(new SiteConnectionApiError('forbidden', 403)),
    })
    await mountPanel(api)
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 'secret')
    await testConnection()
    expect(input('site-connection-secret').value).toBe('')
    await type('site-connection-secret', 'new-secret')
    expect(button('测试连接').disabled).toBe(true)
    expect(button('保存连接').disabled).toBe(true)
    button('重新读取').click()
    await flushPromises()
    expect(button('测试连接').disabled).toBe(true)
    button('重新读取').click()
    await flushPromises()
    expect(button('测试连接').disabled).toBe(false)
    expect(button('保存连接').disabled).toBe(true)
  })

  it.each(['https://other.example.org', 'https://api.example.org/v2'])('不匹配的测试地址不能覆盖草稿或已保存配置：%s', async (address) => {
    const api = makeApi({
      testConnection: vi.fn(async (_siteId, draft) => ({
        site_id: 's1', version: draft.expected_version, api_base_url: address,
        method: draft.method, proof: 'wrong-address-proof', expires_at: '2099-01-01T00:00:00Z',
      })),
    })
    await mountPanel(api)
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 'secret')
    await testConnection()
    expect(input('site-connection-address').value).toBe('https://api.example.org')
    expect(text()).toContain('后端返回的内容不符合约定')
    expect(text()).not.toContain(address)
    expect(button('保存连接').disabled).toBe(true)
  })
  it('填写账号与凭据后测试，发送合同字段；通过后才可以保存', async () => {
    const api = makeApi()
    await mountPanel(api)

    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 's3cret-value')
    expect(button('测试连接').disabled).toBe(false)
    await testConnection()

    expect(api.testConnection).toHaveBeenCalledWith(
      's1',
      {
        account_id: null,
        expected_version: 3,
        api_base_url: 'https://api.example.org',
        method: 'account',
        account: 'admin',
        secret: 's3cret-value',
      },
      expect.anything(),
    )
    expect(text()).toContain('测试通过')
    expect(button('保存连接').disabled).toBe(false)
  })

  it('测试版本冲突后封锁旧版本请求，重读失败/取消不解锁，重读成功只用新版本重测与保存', async () => {
    const fetchConnection = vi.fn()
      .mockResolvedValueOnce(connection({ version: 3 }))
      .mockRejectedValueOnce(new SiteConnectionApiError('failed', 500))
      .mockRejectedValueOnce(new SiteConnectionApiError('cancelled'))
      .mockResolvedValueOnce(connection({ version: 4 }))
    // 命名避免遮蔽模块级 testConnection() 点击辅助函数：测试必须经由真实界面触发。
    const testConnectionMock = vi.fn()
      .mockRejectedValueOnce(new SiteConnectionApiError('version_conflict', 409))
      .mockImplementation(async (siteId, draft) => ({
        site_id: siteId,
        version: draft.expected_version,
        api_base_url: draft.api_base_url,
        method: draft.method,
        proof: 'proof-after-reload',
        expires_at: '2099-01-01T00:00:00Z',
      }))
    const api = makeApi({ fetchConnection, testConnection: testConnectionMock })
    await mountPanel(api)
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 'secret')

    // 第一次测试经真实按钮点击触发，服务端报告版本冲突。
    await testConnection()
    expect(testConnectionMock).toHaveBeenCalledTimes(1)
    expect(testConnectionMock.mock.calls[0]?.[1].expected_version).toBe(3)
    expect(text()).toContain('连接已被更新')
    expect(button('测试连接').disabled).toBe(true)
    expect(button('保存连接').disabled).toBe(true)
    expect(button('重新读取').disabled).toBe(false)

    // 冲突后重试测试与保存都走真实按钮，二者都不发请求。
    await testConnection()
    await saveConnection()
    expect(testConnectionMock).toHaveBeenCalledTimes(1)
    expect(api.saveConnection).not.toHaveBeenCalled()

    // 重读 GET 失败不能解锁。
    button('重新读取').click()
    await flushPromises()
    expect(fetchConnection).toHaveBeenCalledTimes(2)
    expect(button('测试连接').disabled).toBe(true)
    expect(button('保存连接').disabled).toBe(true)

    // 重读 GET 被取消同样不能解锁。
    button('重新读取').click()
    await flushPromises()
    expect(fetchConnection).toHaveBeenCalledTimes(3)
    expect(button('测试连接').disabled).toBe(true)
    expect(button('保存连接').disabled).toBe(true)

    // 编辑草稿也不能绕过冲突门禁。
    await type('site-connection-secret', 'draft-after-conflict')
    expect(button('测试连接').disabled).toBe(true)
    expect(button('保存连接').disabled).toBe(true)

    // 重读成功刷新版本，并通过界面上可见的重新读取结果告知。
    button('重新读取').click()
    await flushPromises()
    expect(fetchConnection).toHaveBeenCalledTimes(4)
    expect(text()).toContain('已重新读取当前连接')
    expect(button('测试连接').disabled).toBe(false)
    expect(button('保存连接').disabled).toBe(true)

    // 第二次测试使用刷新后的 version 4。
    await testConnection()
    expect(testConnectionMock).toHaveBeenCalledTimes(2)
    expect(testConnectionMock.mock.calls[1]?.[1].expected_version).toBe(4)
    expect(button('保存连接').disabled).toBe(false)

    // 保存也必须用新版本，而不是冲突前的旧版本。
    await saveConnection()
    expect(api.saveConnection).toHaveBeenCalledTimes(1)
    expect(api.saveConnection).toHaveBeenCalledWith(
      's1',
      expect.objectContaining({ expected_version: 4 }),
      expect.anything(),
    )
  })

  it('U+FEFF 账号与密码按 Rust 空白规则判为非空并原样发送', async () => {
    const api = makeApi()
    await mountPanel(api)
    await type('site-connection-account', '\uFEFF')
    await type('site-connection-secret', '\uFEFF')

    expect(button('测试连接').disabled).toBe(false)
    await testConnection()
    expect(api.testConnection).toHaveBeenCalledWith(
      's1',
      expect.objectContaining({ account: '\uFEFF', secret: '\uFEFF' }),
      expect.anything(),
    )
  })

  it('上游登录验证失败使用合同文案，不改接入方式，保存仍关闭', async () => {
    const api = makeApi({
      testConnection: vi
        .fn()
        .mockRejectedValue(new SiteConnectionApiError('upstream_verification_required', 422)),
    })
    await mountPanel(api)
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 's3cret-value')
    await testConnection()

    expect(text()).toContain('上游登录验证未通过')
    expect(text()).toContain('当前连接不受影响；可手动选择该站点支持的接入方式。')
    expect((document.getElementById('site-connection-method') as HTMLSelectElement).value).toBe(
      'account',
    )
    expect(text()).toContain('https://api.example.org')
    expect(button('保存连接').disabled).toBe(true)
  })

  it('改任一字段即废止测试；改地址或方式清空旧凭据', async () => {
    const api = makeApi({
      fetchConnection: vi.fn(async () =>
        connection({
          methods: [
            { kind: 'account', account_field: 'username' },
            { kind: 'key', account_field: null },
          ],
        }),
      ),
    })
    await mountPanel(api)
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 's3cret-value')
    await testConnection()
    expect(button('保存连接').disabled).toBe(false)

    await type('site-connection-secret', 'another-value')
    expect(button('保存连接').disabled).toBe(true)
    expect(text()).toContain('请先测试连接')

    await type('site-connection-address', 'https://gateway.example.org')
    expect(input('site-connection-secret').value).toBe('')

    await type('site-connection-secret', 's3cret-value')
    await chooseMethod('key')
    expect(input('site-connection-secret').value).toBe('')
  })

  it('地址只作纯文本，不渲染成可点击外链', async () => {
    await mountPanel(makeApi())
    expect(document.querySelector('a[href*="api.example.org"]')).toBeNull()
  })

  it('不使用浏览器原生弹窗', async () => {
    const alertSpy = vi.spyOn(window, 'alert').mockImplementation(() => {})
    const confirmSpy = vi.spyOn(window, 'confirm').mockImplementation(() => true)
    const promptSpy = vi.spyOn(window, 'prompt').mockImplementation(() => null)

    await mountPanel(
      makeApi({
        testConnection: vi.fn().mockRejectedValue(new SiteConnectionApiError('credential_rejected')),
      }),
    )
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 'bad')
    await testConnection()

    expect(alertSpy).not.toHaveBeenCalled()
    expect(confirmSpy).not.toHaveBeenCalled()
    expect(promptSpy).not.toHaveBeenCalled()
  })
})

describe('API 连接页签：保存与失败', () => {
  async function readyToSave(api: SiteConnectionApi) {
    await mountPanel(api)
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 's3cret-value')
    await testConnection()
  }

  it('保存成功：携带测试证明，清空凭据并更新当前连接', async () => {
    const api = makeApi()
    await readyToSave(api)
    await saveConnection()

    expect(api.saveConnection).toHaveBeenCalledWith(
      's1',
      {
        account_id: null,
        expected_version: 3,
        api_base_url: 'https://api.example.org',
        method: 'account',
        account: 'admin',
        secret: 's3cret-value',
        proof: 'proof-1',
      },
      expect.anything(),
    )
    expect(text()).toContain('连接已保存')
    expect(input('site-connection-secret').value).toBe('')
    expect(button('保存连接').disabled).toBe(true)
  })

  it('版本冲突不显示成功，保留草稿并要求重新读取', async () => {
    const api = makeApi({
      saveConnection: vi
        .fn()
        .mockRejectedValue(new SiteConnectionApiError('version_conflict', 409)),
    })
    await readyToSave(api)
    await saveConnection()

    expect(text()).toContain('连接已被更新')
    expect(text()).not.toContain('连接已保存')
    expect(text()).toContain('https://api.example.org')
    expect(button('保存连接').disabled).toBe(true)
    expect(button('重新读取').disabled).toBe(false)
    expect(api.saveConnection).toHaveBeenCalledTimes(1)

    button('重新读取').click()
    await flushPromises()
    expect(api.fetchConnection).toHaveBeenCalledTimes(2)
    expect(text()).toContain('已重新读取当前连接')
  })

  it('403 撤权时清空凭据，不自动重发保存', async () => {
    const api = makeApi({
      saveConnection: vi.fn().mockRejectedValue(new SiteConnectionApiError('forbidden', 403)),
    })
    await readyToSave(api)
    await saveConnection()

    expect(text()).toContain('没有配置这个连接的权限')
    expect(input('site-connection-secret').value).toBe('')
    expect(button('保存连接').disabled).toBe(true)
    expect(api.saveConnection).toHaveBeenCalledTimes(1)
    await type('site-connection-secret', 'new-secret')
    expect(button('测试连接').disabled).toBe(true)
    button('重新读取').click()
    await flushPromises()
    expect(button('测试连接').disabled).toBe(false)
    expect(button('保存连接').disabled).toBe(true)
  })

  it('未知保存结果只重新 GET 核对，不重发 PUT，也不宣布成功', async () => {
    const fetchConnection = vi.fn(async () => connection())
    const api = makeApi({
      fetchConnection,
      saveConnection: vi.fn().mockRejectedValue(new SiteConnectionApiError('network')),
    })
    await readyToSave(api)
    await saveConnection()

    expect(api.saveConnection).toHaveBeenCalledTimes(1)
    // 首次读取 + 结果未知后的核对读取。
    expect(fetchConnection).toHaveBeenCalledTimes(2)
    expect(text()).toContain('保存结果未知：已重新读取核对')
    expect(text()).toContain('不能证明上次保存成功')
    expect(text()).not.toContain('连接已保存')
    expect(button('保存连接').disabled).toBe(true)
  })

  it('迟到的测试结果在换站点后被丢弃', async () => {
    let resolveReceipt!: (value: unknown) => void
    const pending = new Promise((resolve) => {
      resolveReceipt = resolve
    })
    const api = makeApi({
      fetchConnection: vi.fn(async (siteId) =>
        connection({ site_id: siteId, version: 0, connection: null }),
      ),
      testConnection: vi.fn(() => pending as never),
    })
    const wrapper = await mountPanel(api)
    await type('site-connection-address', 'https://api.example.org')
    await type('site-connection-account', 'admin')
    await type('site-connection-secret', 's3cret-value')
    await testConnection()

    await wrapper.setProps({ siteId: 's2' })
    await flushPromises()
    resolveReceipt({
      site_id: 's1',
      version: 0,
      api_base_url: 'https://api.example.org',
      method: 'account',
      proof: 'late-proof',
      expires_at: '2099-01-01T00:00:00Z',
    })
    await flushPromises()

    expect(document.querySelector('[data-testid="site-connection-notice"]')).toBeNull()
    expect(text()).not.toContain('现在可以保存连接')
    expect(api.saveConnection).not.toHaveBeenCalled()
  })
})
