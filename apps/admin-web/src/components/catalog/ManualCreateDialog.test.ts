import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { CatalogApiError, type CatalogMetadata } from '@/api/catalog'
import type { ManualCreateApi } from '@/api/catalog-manual'
import type { ManualTarget } from '@/composables/useCatalogManualCreate'
import ManualCreateDialog from './ManualCreateDialog.vue'

// 手动新增对话框：显式读父级版本，失败保留草稿，未知结果绝不宣告已创建。

afterEach(() => {
  document.body.innerHTML = ''
})

function parentRecord(kind: 'site' | 'group', id: string, version: number): CatalogMetadata {
  return kind === 'site'
    ? { id, kind, version, display_name: '父级', icon_mode: 'automatic' }
    : { id, kind, version, display_name: '父级' }
}

function makeApi(overrides: Partial<ManualCreateApi> = {}): ManualCreateApi {
  return {
    fetchParent: vi.fn(async (kind, id) => parentRecord(kind as 'site' | 'group', id, 3)),
    createManual: vi.fn(async (kind, parentId, input) => ({
      kind,
      id: 'n1',
      parent_id: parentId,
      parent_version: input.expected_parent_version,
      stable_key: input.stable_key,
      display_name: input.display_name,
      version: 1 as const,
      listed: false as const,
    })),
    ...overrides,
  }
}

const lineTarget: ManualTarget = { kind: 'line', parentId: 'g1', parentName: '分组一' }
const groupTarget: ManualTarget = { kind: 'group', parentId: 's1', parentName: '站点一' }

async function openDialog(api: ManualCreateApi, target: ManualTarget = lineTarget) {
  const wrapper = mount(ManualCreateDialog, {
    props: { open: true, target, api },
    attachTo: document.body,
  })
  await flushPromises()
  return wrapper
}

const text = () => document.body.textContent ?? ''

function submitButton(): HTMLButtonElement {
  const button = document.querySelector<HTMLButtonElement>(
    '[data-slot="dialog-content"] button[type="submit"]',
  )
  if (!button) throw new Error('找不到提交按钮')
  return button
}

function reloadButton(): HTMLButtonElement | undefined {
  return [...document.querySelectorAll<HTMLButtonElement>('[data-slot="dialog-content"] button')].find(
    (button) => /重新读取父级版本/.test(button.textContent ?? ''),
  )
}

async function fill(key: string, name: string) {
  for (const [id, value] of [
    ['manual-key', key],
    ['manual-name', name],
  ] as const) {
    const input = document.getElementById(id) as HTMLInputElement
    input.value = value
    input.dispatchEvent(new Event('input'))
  }
  await flushPromises()
}

describe('手动新增对话框：目标与结构', () => {
  it('新增分组读取站点版本，标题与标签按类型给出', async () => {
    const api = makeApi()
    await openDialog(api, groupTarget)
    expect(api.fetchParent).toHaveBeenCalledWith('site', 's1', expect.anything())
    expect(text()).toContain('新增分组')
    expect(text()).toContain('所属站点：站点一')
    expect(text()).toContain('上游分组键')
    expect(text()).toContain('父级资料 v3')
    expect(api.createManual).not.toHaveBeenCalled()
  })

  it('新增模型线路读取分组版本', async () => {
    const api = makeApi()
    await openDialog(api)
    expect(api.fetchParent).toHaveBeenCalledWith('group', 'g1', expect.anything())
    expect(text()).toContain('新增模型线路')
    expect(text()).toContain('所属分组：分组一')
    expect(text()).toContain('模型调用键')
  })

  it('窄屏结构：宽度随视口收缩，字段在单列表单里，关闭按钮有可读名称', async () => {
    await openDialog(makeApi())
    const content = document.querySelector('[data-slot="dialog-content"]')!
    expect(content.className).toContain('w-[min(94vw,34rem)]')
    const form = content.querySelector('form')!
    expect(form.className).toContain('space-y-4')
    expect(form.querySelectorAll('input')).toHaveLength(2)
    expect(content.textContent).toContain('关闭新增')
    expect(form.querySelector('label[for="manual-key"]')).not.toBeNull()
    expect(form.querySelector('label[for="manual-name"]')).not.toBeNull()
  })

  it('不使用浏览器原生弹窗', async () => {
    const alertSpy = vi.spyOn(window, 'alert').mockImplementation(() => {})
    const confirmSpy = vi.spyOn(window, 'confirm').mockImplementation(() => true)
    const promptSpy = vi.spyOn(window, 'prompt').mockImplementation(() => null)
    await openDialog(makeApi({ createManual: vi.fn().mockRejectedValue(new CatalogApiError('conflict', 409)) }))
    await fill('k', '名')
    submitButton().click()
    await flushPromises()
    expect(alertSpy).not.toHaveBeenCalled()
    expect(confirmSpy).not.toHaveBeenCalled()
    expect(promptSpy).not.toHaveBeenCalled()
  })
})

describe('手动新增对话框：输入边界', () => {
  it('键首尾有空白或名称含控制字符时禁用提交并标记非法', async () => {
    const api = makeApi()
    await openDialog(api)
    await fill(' vendor/x', '对话模型')
    expect(submitButton().disabled).toBe(true)
    expect(document.getElementById('manual-key')?.getAttribute('aria-invalid')).toBe('true')
    expect(text()).toContain('首尾不能有空白')
    await fill('vendor/x', '\t对话')
    expect(submitButton().disabled).toBe(true)
    expect(document.getElementById('manual-name')?.getAttribute('aria-invalid')).toBe('true')
    submitButton().click()
    await flushPromises()
    expect(api.createManual).not.toHaveBeenCalled()
  })

  it('键原样发送：保留大小写、命名空间与内部空格', async () => {
    const api = makeApi()
    await openDialog(api)
    await fill('Vendor/Model V2', '  对话模型  ')
    submitButton().click()
    await flushPromises()
    expect(api.createManual).toHaveBeenCalledWith(
      'line',
      'g1',
      { expected_parent_version: 3, stable_key: 'Vendor/Model V2', display_name: '对话模型' },
      expect.anything(),
    )
  })
})

describe('手动新增对话框：成功、拒绝与未知', () => {
  it('成功后宣告已创建并通知调用方，之后同一草稿不能再提交', async () => {
    const api = makeApi()
    const wrapper = await openDialog(api)
    await fill('vendor/model-v2', '对话模型')
    document.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }))
    await flushPromises()
    expect(text()).toContain('已创建')
    expect(text()).toContain('未上架')
    expect(wrapper.emitted('created')?.[0]?.[0]).toMatchObject({ id: 'n1', listed: false, version: 1 })
    expect(submitButton().disabled).toBe(true)
    submitButton().click()
    await flushPromises()
    expect(api.createManual).toHaveBeenCalledTimes(1)
  })

  it('409 保留草稿、不自动重发，焦点交给重读按钮', async () => {
    const api = makeApi({ createManual: vi.fn().mockRejectedValue(new CatalogApiError('conflict', 409)) })
    const wrapper = await openDialog(api)
    await fill('vendor/model-v2', '对话模型')
    submitButton().click()
    await flushPromises()
    expect(text()).toContain('版本或重复冲突')
    expect((document.getElementById('manual-key') as HTMLInputElement).value).toBe('vendor/model-v2')
    expect(submitButton().disabled).toBe(true)
    expect(document.activeElement).toBe(reloadButton())
    expect(api.createManual).toHaveBeenCalledTimes(1)
    expect(api.fetchParent).toHaveBeenCalledTimes(1)
    expect(wrapper.emitted('created')).toBeUndefined()
  })

  it('403 保持登录、不宣布创建，重读前不能提交', async () => {
    const api = makeApi({ createManual: vi.fn().mockRejectedValue(new CatalogApiError('forbidden', 403)) })
    const wrapper = await openDialog(api)
    await fill('k', '名')
    submitButton().click()
    await flushPromises()
    expect(text()).toContain('没有新增权限')
    expect(text()).not.toContain('已创建')
    expect(submitButton().disabled).toBe(true)
    expect(wrapper.emitted('created')).toBeUndefined()
  })

  it('422 提示检查原草稿，改正后仍可再提交', async () => {
    const api = makeApi({ createManual: vi.fn().mockRejectedValueOnce(new CatalogApiError('invalid', 422)) })
    await openDialog(api)
    await fill('k', '名')
    submitButton().click()
    await flushPromises()
    expect(text()).toContain('提交的内容不完整或不合法')
    expect((document.getElementById('manual-name') as HTMLInputElement).value).toBe('名')
    expect(submitButton().disabled).toBe(false)
  })

  it.each([
    ['网络', new CatalogApiError('network')],
    ['超时', new CatalogApiError('timeout')],
    ['5xx', new CatalogApiError('failed', 503)],
    ['身份不符的 201 回执', new CatalogApiError('invalid_response', 201, '回执的父级与本次选定的父级不一致。')],
  ])('%s：不宣告已创建，保留草稿，提示先核对', async (_name, error) => {
    const api = makeApi({ createManual: vi.fn().mockRejectedValue(error) })
    const wrapper = await openDialog(api)
    await fill('k', '名')
    submitButton().click()
    await flushPromises()
    expect(text()).toContain('提交结果未知')
    expect(text()).toContain('不能证明上一次提交是否成功')
    expect(text()).not.toContain('已创建')
    expect(submitButton().disabled).toBe(true)
    expect(wrapper.emitted('created')).toBeUndefined()
    // 重读只换父级版本，仍不宣告创建；之后由管理员显式再提交。
    reloadButton()!.click()
    await flushPromises()
    expect(api.fetchParent).toHaveBeenCalledTimes(2)
    expect(text()).not.toContain('已创建')
    expect(api.createManual).toHaveBeenCalledTimes(1)
    expect(submitButton().disabled).toBe(false)
  })

  it('提交进行中拒绝重复点击，关闭按钮被禁用', async () => {
    let release!: () => void
    const gate = new Promise<void>((resolve) => (release = resolve))
    const base = makeApi()
    const api = makeApi({
      createManual: vi.fn(async (...args: Parameters<ManualCreateApi['createManual']>) => {
        await gate
        return base.createManual(...args)
      }),
    })
    await openDialog(api)
    await fill('k', '名')
    submitButton().click()
    await flushPromises()
    expect(submitButton().disabled).toBe(true)
    submitButton().click()
    const close = [...document.querySelectorAll<HTMLButtonElement>('button')].find((b) =>
      (b.textContent ?? '').includes('关闭新增'),
    )
    expect(close?.disabled).toBe(true)
    release()
    await flushPromises()
    expect(api.createManual).toHaveBeenCalledTimes(1)
  })
})

describe('手动新增对话框：切换与关闭隔离', () => {
  it('换父级后重新读取并清空草稿', async () => {
    const api = makeApi()
    const wrapper = await openDialog(api)
    await fill('k', '名')
    await wrapper.setProps({ target: { kind: 'line', parentId: 'g2', parentName: '分组二' } })
    await flushPromises()
    expect(api.fetchParent).toHaveBeenLastCalledWith('group', 'g2', expect.anything())
    expect((document.getElementById('manual-key') as HTMLInputElement).value).toBe('')
  })

  it('关闭后迟到的成功回执不通知调用方', async () => {
    let release!: () => void
    const gate = new Promise<void>((resolve) => (release = resolve))
    const base = makeApi()
    const api = makeApi({
      createManual: vi.fn(async (...args: Parameters<ManualCreateApi['createManual']>) => {
        await gate
        return base.createManual(...args)
      }),
    })
    const wrapper = await openDialog(api)
    await fill('k', '名')
    submitButton().click()
    await flushPromises()
    await wrapper.setProps({ open: false })
    release()
    await flushPromises()
    expect(wrapper.emitted('created')).toBeUndefined()
  })
})
