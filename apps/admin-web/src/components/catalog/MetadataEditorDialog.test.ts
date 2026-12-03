import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { CatalogApiError, type CatalogMetadata, type MetadataApi } from '@/api/catalog'
import { Dialog } from '@/components/ui/dialog'
import type { MetadataTarget } from '@/composables/useCatalogMetadata'
import MetadataEditorDialog from './MetadataEditorDialog.vue'

// 资料编辑对话框：只改展示资料，冲突保留草稿等待人工重读，未知结果绝不宣布成功。

afterEach(() => {
  document.body.innerHTML = ''
})

function record(
  kind: CatalogMetadata['kind'],
  id: string,
  version: number,
  displayName: string,
  iconMode: CatalogMetadata['icon_mode'] = 'automatic',
): CatalogMetadata {
  return kind === 'site'
    ? { id, kind, version, display_name: displayName, icon_mode: iconMode }
    : { id, kind, version, display_name: displayName }
}

function makeApi(overrides: Partial<MetadataApi> = {}): MetadataApi {
  return {
    fetchMetadata: vi.fn(async (kind, id) => record(kind, id, 3, '星云样例站')),
    saveMetadata: vi.fn(async (kind, id, input) =>
      record(kind, id, input.expected_version + 1, input.display_name, 'automatic'),
    ),
    ...overrides,
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => {
    resolve = done
  })
  return { promise, resolve }
}

async function openDialog(
  api: MetadataApi,
  target: MetadataTarget = { kind: 'site', id: 's1', name: '星云样例站' },
) {
  const wrapper = mount(MetadataEditorDialog, {
    props: { open: true, target, api },
    attachTo: document.body,
  })
  await flushPromises()
  return wrapper
}

function text(): string {
  return document.body.textContent ?? ''
}

function submitButton(): HTMLButtonElement {
  const button = document.querySelector<HTMLButtonElement>(
    '[data-slot="dialog-content"] button[type="submit"]',
  )
  if (!button) throw new Error('找不到保存按钮')
  return button
}

function reloadButton(): HTMLButtonElement | undefined {
  return [...document.querySelectorAll<HTMLButtonElement>('[data-slot="dialog-content"] button')].find(
    (button) => /读取新版|重新读取当前资料/.test(button.textContent ?? ''),
  )
}

async function typeName(value: string) {
  const input = document.getElementById('metadata-name') as HTMLInputElement
  input.value = value
  input.dispatchEvent(new Event('input'))
  await flushPromises()
}

function chooseFile(file: File) {
  const input = document.getElementById('metadata-icon-file') as HTMLInputElement
  Object.defineProperty(input, 'files', { value: [file], configurable: true })
  input.dispatchEvent(new Event('change'))
}

describe('资料编辑对话框：基本流程', () => {
  it('打开后读取当前资料，标题与说明按对象类型给出', async () => {
    const api = makeApi()
    await openDialog(api)

    expect(api.fetchMetadata).toHaveBeenCalledWith('site', 's1', expect.anything())
    expect(text()).toContain('编辑站点资料')
    expect(text()).toContain('当前已保存（v3）')
    expect(document.getElementById('metadata-name')).not.toBeNull()
    expect(submitButton().disabled).toBe(false)
  })

  it('分组与线路对话框不显示图标设置', async () => {
    const api = makeApi()
    await openDialog(api, { kind: 'group', id: 'g1', name: '样例分组' })
    expect(text()).toContain('编辑分组资料')
    expect(text()).not.toContain('站点图标')
    document.body.innerHTML = ''

    const api2 = makeApi()
    await openDialog(api2, { kind: 'line', id: 'l1', name: '样例线路' })
    expect(text()).toContain('编辑模型线路资料')
    expect(text()).not.toContain('站点图标')
  })

  it('保存成功后显示成功说明并通知调用方刷新', async () => {
    const api = makeApi()
    const wrapper = await openDialog(api)
    await typeName('新的站点名')

    submitButton().click()
    await flushPromises()

    expect(api.saveMetadata).toHaveBeenCalledWith(
      'site',
      's1',
      { expected_version: 3, display_name: '新的站点名' },
      expect.anything(),
    )
    expect(text()).toContain('资料已保存')
    expect(wrapper.emitted('saved')?.[0]?.[0]).toMatchObject({
      id: 's1',
      kind: 'site',
      version: 4,
      display_name: '新的站点名',
    })
    expect(text()).toContain('当前已保存（v4）')
  })

  it('本地名称不合法时不发请求，并把焦点放回名称输入框', async () => {
    const api = makeApi()
    await openDialog(api)
    await typeName('   ')

    submitButton().click()
    await flushPromises()

    expect(api.saveMetadata).not.toHaveBeenCalled()
    expect(text()).toContain('请填写显示名称')
    expect(submitButton().disabled).toBe(true)
  })

  it('首尾制表符不会被裁成合法名称：标记非法、不发请求', async () => {
    const api = makeApi()
    await openDialog(api)
    await typeName('\t新的站点名')

    expect(submitButton().disabled).toBe(true)
    expect(document.getElementById('metadata-name')?.getAttribute('aria-invalid')).toBe('true')
    expect(text()).toContain('不能包含换行')

    submitButton().click()
    await flushPromises()
    expect(api.saveMetadata).not.toHaveBeenCalled()
  })

  it('纯控制字符显示为非法输入，而不是当作空名称', async () => {
    const api = makeApi()
    await openDialog(api)
    await typeName('\t')

    expect(text()).toContain('不能包含换行')
    expect(document.getElementById('metadata-name')?.getAttribute('aria-invalid')).toBe('true')
    expect(submitButton().disabled).toBe(true)
  })

  it('不使用浏览器原生弹窗', async () => {
    const alertSpy = vi.spyOn(window, 'alert').mockImplementation(() => {})
    const confirmSpy = vi.spyOn(window, 'confirm').mockImplementation(() => true)
    const promptSpy = vi.spyOn(window, 'prompt').mockImplementation(() => null)

    const api = makeApi({ saveMetadata: vi.fn().mockRejectedValue(new CatalogApiError('conflict', 409)) })
    await openDialog(api)
    await typeName('新名字')
    submitButton().click()
    await flushPromises()

    expect(alertSpy).not.toHaveBeenCalled()
    expect(confirmSpy).not.toHaveBeenCalled()
    expect(promptSpy).not.toHaveBeenCalled()
  })
})

describe('资料编辑对话框：冲突与未知结果', () => {
  it('版本冲突保留草稿，阻止直接重发，并把焦点交给重读按钮', async () => {
    const api = makeApi({
      saveMetadata: vi.fn().mockRejectedValue(new CatalogApiError('conflict', 409, '版本过期')),
    })
    await openDialog(api)
    await typeName('我的新名字')

    submitButton().click()
    await flushPromises()

    expect(text()).toContain('版本冲突')
    expect((document.getElementById('metadata-name') as HTMLInputElement).value).toBe('我的新名字')
    expect(text()).toContain('本次提交快照')
    expect(submitButton().disabled).toBe(true)
    expect(document.activeElement).toBe(reloadButton())
    // 冲突后不会自动重读，也不会自动重发。
    expect(api.fetchMetadata).toHaveBeenCalledTimes(1)
    expect(api.saveMetadata).toHaveBeenCalledTimes(1)
  })

  it('显式重读后保留草稿，再由人工提交新版本', async () => {
    const fetchMetadata = vi
      .fn()
      .mockResolvedValueOnce(record('site', 's1', 3, '星云样例站'))
      .mockResolvedValueOnce(record('site', 's1', 4, '别人的名字'))
    const saveMetadata = vi
      .fn()
      .mockRejectedValueOnce(new CatalogApiError('conflict', 409))
      .mockResolvedValueOnce(record('site', 's1', 5, '我的新名字'))
    const api = makeApi({ fetchMetadata, saveMetadata })

    await openDialog(api)
    await typeName('我的新名字')
    submitButton().click()
    await flushPromises()

    reloadButton()!.click()
    await flushPromises()

    expect(text()).toContain('当前已保存（v4）')
    expect(text()).toContain('别人的名字')
    expect((document.getElementById('metadata-name') as HTMLInputElement).value).toBe('我的新名字')
    expect(submitButton().disabled).toBe(false)

    submitButton().click()
    await flushPromises()

    expect(saveMetadata).toHaveBeenLastCalledWith(
      'site',
      's1',
      { expected_version: 4, display_name: '我的新名字' },
      expect.anything(),
    )
  })

  it('结果未知时说明读取不等于上次保存成功，并保持保存禁用', async () => {
    const api = makeApi({
      saveMetadata: vi.fn().mockRejectedValue(new CatalogApiError('failed', 503)),
    })
    await openDialog(api)
    await typeName('新名字')

    submitButton().click()
    await flushPromises()

    expect(text()).toContain('提交结果未知')
    expect(text()).toContain('不能证明上一次保存成功')
    expect(text()).not.toContain('资料已保存')
    expect(submitButton().disabled).toBe(true)
    expect(reloadButton()).toBeDefined()
  })

  it('403 说明没有写权限，不显示成功，也不自动重发', async () => {
    const saveMetadata = vi.fn().mockRejectedValue(new CatalogApiError('forbidden', 403))
    const api = makeApi({ saveMetadata })
    await openDialog(api)
    await typeName('新名字')

    submitButton().click()
    await flushPromises()

    expect(text()).toContain('没有保存这份资料的权限')
    expect(text()).not.toContain('资料已保存')
    expect(submitButton().disabled).toBe(true)
    expect(saveMetadata).toHaveBeenCalledTimes(1)
  })
})

describe('资料编辑对话框：本机图标', () => {
  const PNG_BYTES = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])

  it('超过大小上限的图片不读取、不预览，并给出原因', async () => {
    const api = makeApi()
    await openDialog(api)

    const radio = document.querySelector<HTMLInputElement>('input[name="metadata-icon"][value="custom"]')
    radio!.click()
    await flushPromises()

    chooseFile(new File([new Uint8Array(262_145)], 'big.png', { type: 'image/png' }))
    await flushPromises()

    expect(text()).toContain('超过')
    expect(document.querySelector('[data-slot="dialog-content"] img')).toBeNull()
    expect(text()).not.toContain('big.png ·')
  })

  it('选择本机 PNG 后局部预览文件名与大小，保存时发送原始 base64', async () => {
    const saveMetadata = vi.fn(async (kind, id, input) =>
      record(kind, id, input.expected_version + 1, input.display_name, 'custom'),
    )
    const api = makeApi({ saveMetadata })
    await openDialog(api)

    document
      .querySelector<HTMLInputElement>('input[name="metadata-icon"][value="custom"]')!
      .click()
    await flushPromises()
    chooseFile(new File([PNG_BYTES], 'logo.png', { type: 'image/png' }))
    // FileReader 走的是事件循环，不是微任务：等本地预览真正出现。
    await vi.waitFor(() => {
      expect(text()).toContain('logo.png')
    })

    expect(document.querySelector('[data-slot="dialog-content"] img')).not.toBeNull()

    submitButton().click()
    await flushPromises()

    const sent = saveMetadata.mock.calls[0]![2] as { icon?: Record<string, unknown> }
    expect(sent.icon).toMatchObject({ mode: 'custom', media_type: 'image/png' })
    expect(text()).toContain('资料已保存')
  })
})

describe('资料编辑对话框：保存期间关闭门禁', () => {
  it('保存进行中按 Esc 不会关闭、清空草稿或终止请求，回执到达后照常处理', async () => {
    const pending = deferred<CatalogMetadata>()
    const saveMetadata = vi.fn(() => pending.promise)
    const wrapper = await openDialog(makeApi({ saveMetadata }))
    await typeName('我的新名字')

    submitButton().click()
    await flushPromises()
    expect(saveMetadata).toHaveBeenCalledTimes(1)

    // 保存未决时按 Esc：不能 reset()（那会 abort 请求、清空草稿与提交快照）。
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()

    expect(document.querySelector('[data-slot="dialog-content"]')).not.toBeNull()
    expect((document.getElementById('metadata-name') as HTMLInputElement).value).toBe('我的新名字')
    expect(text()).toContain('本次提交快照')
    expect(wrapper.emitted('update:open')).toBeUndefined()

    // 迟到的保存回执仍被当成这次请求：照常宣布保存并通知调用方刷新。
    pending.resolve(record('site', 's1', 4, '我的新名字', 'automatic'))
    await flushPromises()

    expect(wrapper.emitted('saved')).toBeTruthy()
    expect(text()).toContain('资料已保存')
  })

  it('保存进行中收到 update:open=false（外部关闭）也不卸载编辑器', async () => {
    const pending = deferred<CatalogMetadata>()
    const wrapper = await openDialog(makeApi({ saveMetadata: vi.fn(() => pending.promise) }))
    await typeName('我的新名字')
    submitButton().click()
    await flushPromises()

    wrapper.findComponent(Dialog).vm.$emit('update:open', false)
    await flushPromises()

    expect(wrapper.emitted('update:open')).toBeUndefined()
    expect(document.querySelector('[data-slot="dialog-content"]')).not.toBeNull()
    expect((document.getElementById('metadata-name') as HTMLInputElement).value).toBe('我的新名字')

    pending.resolve(record('site', 's1', 4, '我的新名字'))
    await flushPromises()
    expect(wrapper.emitted('saved')).toBeTruthy()
  })

  it('保存完成后正常的关闭控制仍然可用', async () => {
    const wrapper = await openDialog(makeApi())
    await typeName('新的站点名')
    submitButton().click()
    await flushPromises()
    expect(text()).toContain('资料已保存')

    // 保存结束后不再拦截：Esc 走正常的 update:open=false。
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()
    expect(wrapper.emitted('update:open')?.[0]).toEqual([false])
  })
})
