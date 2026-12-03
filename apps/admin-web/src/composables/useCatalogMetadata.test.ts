import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError, type CatalogMetadata, type MetadataApi } from '@/api/catalog'
import { useCatalogMetadata, parseIconDataUrl } from './useCatalogMetadata'

// 资料编辑状态机：草稿、冲突、重读与迟到结果都是这里的行为。

function record(
  kind: CatalogMetadata['kind'],
  id: string,
  version: number,
  displayName: string,
  iconMode: CatalogMetadata['icon_mode'] = kind === 'site' ? 'automatic' : undefined,
): CatalogMetadata {
  return kind === 'site'
    ? { id, kind, version, display_name: displayName, icon_mode: iconMode ?? 'automatic' }
    : { id, kind, version, display_name: displayName }
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((done, fail) => {
    resolve = done
    reject = fail
  })
  return { promise, resolve, reject }
}

function makeApi(overrides: Partial<MetadataApi> = {}): MetadataApi {
  return {
    fetchMetadata: vi.fn(async (kind, id) => record(kind, id, 3, '原名')),
    saveMetadata: vi.fn(async (kind, id, input) =>
      record(kind, id, input.expected_version + 1, input.display_name, input.icon?.mode as never),
    ),
    ...overrides,
  }
}

const PNG_BYTES = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00])
const JPEG_BYTES = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10])

describe('资料编辑：读取与草稿', () => {
  it('打开时按当前对象读取，草稿从服务端记录开始', async () => {
    const api = makeApi()
    const editor = useCatalogMetadata({ api })

    await editor.open({ kind: 'site', id: 's1', name: '旧名字' })

    expect(api.fetchMetadata).toHaveBeenCalledWith('site', 's1', expect.anything())
    expect(editor.phase.value).toBe('ready')
    expect(editor.record.value).toEqual({
      id: 's1',
      kind: 'site',
      version: 3,
      display_name: '原名',
      icon_mode: 'automatic',
    })
    expect(editor.draftName.value).toBe('原名')
    expect(editor.draftIconMode.value).toBe('keep')
    expect(editor.canSave.value).toBe(true)
  })

  it('两次快速选择不同对象时，先发的迟到读取不会覆盖后选对象', async () => {
    const first = deferred<CatalogMetadata>()
    const second = deferred<CatalogMetadata>()
    const fetchMetadata = vi
      .fn()
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise)
    const editor = useCatalogMetadata({ api: makeApi({ fetchMetadata }) })

    const openSite = editor.open({ kind: 'site', id: 's1', name: '甲站' })
    const openGroup = editor.open({ kind: 'group', id: 'g1', name: '乙组' })

    second.resolve(record('group', 'g1', 2, '乙组'))
    await openGroup
    first.resolve(record('site', 's1', 9, '甲站'))
    await openSite

    expect(editor.target.value).toEqual({ kind: 'group', id: 'g1', name: '乙组' })
    expect(editor.record.value?.id).toBe('g1')
    expect(editor.draftName.value).toBe('乙组')
  })

  it('关闭或换对象后迟到的读取不再落地', async () => {
    const pending = deferred<CatalogMetadata>()
    const editor = useCatalogMetadata({ api: makeApi({ fetchMetadata: vi.fn(() => pending.promise) }) })

    const opening = editor.open({ kind: 'site', id: 's1', name: '甲站' })
    editor.reset()
    pending.resolve(record('site', 's1', 3, '甲站'))
    await opening

    expect(editor.target.value).toBeNull()
    expect(editor.record.value).toBeNull()
    expect(editor.phase.value).toBe('idle')
  })

  it('错对象的读取回执按失败处理，不进入草稿', async () => {
    const editor = useCatalogMetadata({
      api: makeApi({ fetchMetadata: vi.fn(async () => record('group', 'g9', 1, '别组')) }),
    })
    await editor.open({ kind: 'group', id: 'g1', name: '本组' })
    expect(editor.phase.value).toBe('error')
    expect(editor.record.value).toBeNull()
    expect(editor.draftName.value).toBe('')
  })
})

describe('资料编辑：版本冲突与人工重读', () => {
  function conflictApi() {
    const fetchMetadata = vi
      .fn()
      .mockResolvedValueOnce(record('site', 's1', 3, '原名'))
      .mockResolvedValueOnce(record('site', 's1', 4, '别人的名字'))
    const saveMetadata = vi
      .fn()
      .mockRejectedValueOnce(new CatalogApiError('conflict', 409, '版本过期'))
      .mockResolvedValueOnce(record('site', 's1', 5, '我的新名字'))
    return { api: makeApi({ fetchMetadata, saveMetadata }), fetchMetadata, saveMetadata }
  }

  it('409 保留草稿与提交快照，阻止再次提交直到显式重读', async () => {
    const { api, saveMetadata } = conflictApi()
    const editor = useCatalogMetadata({ api })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })
    editor.draftName.value = '我的新名字'

    const result = await editor.save()

    expect(result.ok).toBe(false)
    expect(editor.conflict.value).toBe(true)
    expect(editor.notice.value).toBeNull()
    expect(editor.draftName.value).toBe('我的新名字')
    expect(editor.submitted.value).toEqual({
      version: 3,
      display_name: '我的新名字',
      icon_mode: null,
    })
    expect(editor.canSave.value).toBe(false)
    expect(String(editor.saveBlocker.value)).toContain('版本冲突')
    expect(saveMetadata).toHaveBeenCalledTimes(1)
  })

  it('显式重读换基线但不动草稿，之后由人工以新版本再次提交', async () => {
    const { api, saveMetadata } = conflictApi()
    const editor = useCatalogMetadata({ api })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })
    editor.draftName.value = '我的新名字'
    await editor.save()

    await editor.reload()

    expect(editor.record.value).toEqual({
      id: 's1',
      kind: 'site',
      version: 4,
      display_name: '别人的名字',
      icon_mode: 'automatic',
    })
    expect(editor.draftName.value).toBe('我的新名字')
    expect(editor.conflict.value).toBe(false)
    expect(editor.canSave.value).toBe(true)

    const result = await editor.save()
    expect(result.ok).toBe(true)
    // 人工重读之后，提交的是重读得到的版本；从不自动改写后再发。
    expect(saveMetadata).toHaveBeenLastCalledWith(
      'site',
      's1',
      { expected_version: 4, display_name: '我的新名字' },
      expect.anything(),
    )
    expect(editor.record.value?.version).toBe(5)
    expect(editor.draftName.value).toBe('我的新名字')
  })

  it('冲突后不自动重读：没有管理员动作就保持冲突状态', async () => {
    const { api, fetchMetadata } = conflictApi()
    const editor = useCatalogMetadata({ api })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })
    editor.draftName.value = '我的新名字'
    await editor.save()
    expect(fetchMetadata).toHaveBeenCalledTimes(1)
    expect(editor.canSave.value).toBe(false)
  })
})

describe('资料编辑：未知结果与权限', () => {
  it('网络中断不宣称保存成功，必须先重读', async () => {
    const editor = useCatalogMetadata({
      api: makeApi({ saveMetadata: vi.fn().mockRejectedValue(new CatalogApiError('network')) }),
    })
    await editor.open({ kind: 'group', id: 'g1', name: '原名' })
    editor.draftName.value = '新名字'

    const result = await editor.save()

    expect(result.ok).toBe(false)
    expect(editor.notice.value).toBeNull()
    expect(editor.resultUnknown.value).toBe(true)
    expect(editor.canSave.value).toBe(false)
    expect(String(editor.saveBlocker.value)).toContain('结果未知')
  })

  it('服务不可用与不合约回执同样按结果未知处理', async () => {
    for (const error of [
      new CatalogApiError('failed', 503),
      new CatalogApiError('timeout'),
      new CatalogApiError('invalid_response', 200),
    ]) {
      const editor = useCatalogMetadata({
        api: makeApi({ saveMetadata: vi.fn().mockRejectedValue(error) }),
      })
      await editor.open({ kind: 'line', id: 'l1', name: '原名' })
      editor.draftName.value = '新名字'
      await editor.save()
      expect(editor.resultUnknown.value).toBe(true)
      expect(editor.notice.value).toBeNull()
    }
  })

  it('保存回执指向别的对象时按结果未知处理', async () => {
    const editor = useCatalogMetadata({
      api: makeApi({
        saveMetadata: vi.fn(async () => record('group', 'g9', 4, '别组')),
      }),
    })
    await editor.open({ kind: 'group', id: 'g1', name: '本组' })
    editor.draftName.value = '新名字'
    const result = await editor.save()

    expect(result.ok).toBe(false)
    expect(editor.resultUnknown.value).toBe(true)
    expect(editor.record.value?.id).toBe('g1')
    expect(editor.record.value?.version).toBe(3)
    expect(editor.notice.value).toBeNull()
  })

  it('403 保留会话但清掉写权，不宣布成功也不自动重发', async () => {
    const saveMetadata = vi.fn().mockRejectedValue(new CatalogApiError('forbidden', 403))
    const editor = useCatalogMetadata({ api: makeApi({ saveMetadata }) })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })
    editor.draftName.value = '新名字'

    await editor.save()

    expect(editor.denied.value).toBe(true)
    expect(editor.notice.value).toBeNull()
    expect(editor.draftName.value).toBe('新名字')
    expect(editor.canSave.value).toBe(false)
    expect(saveMetadata).toHaveBeenCalledTimes(1)
  })

  it('422 允许修正后直接重试，不进入冲突或未知状态', async () => {
    const saveMetadata = vi
      .fn()
      .mockRejectedValueOnce(new CatalogApiError('invalid', 422, '名称不合法'))
      .mockResolvedValueOnce(record('group', 'g1', 4, '新名字'))
    const editor = useCatalogMetadata({ api: makeApi({ saveMetadata }) })
    await editor.open({ kind: 'group', id: 'g1', name: '原名' })
    editor.draftName.value = '新名字'

    await editor.save()
    expect(editor.canSave.value).toBe(true)
    expect(editor.conflict.value).toBe(false)
    expect(editor.resultUnknown.value).toBe(false)

    const retry = await editor.save()
    expect(retry.ok).toBe(true)
  })

  it('本地名称不合格时不发写请求', async () => {
    const saveMetadata = vi.fn()
    const editor = useCatalogMetadata({ api: makeApi({ saveMetadata }) })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })
    editor.draftName.value = '   '

    const result = await editor.save()

    expect(result.ok).toBe(false)
    expect(saveMetadata).not.toHaveBeenCalled()
    expect(String(editor.saveBlocker.value)).toContain('显示名称')
  })

  it('页面离开（stop）后迟到的保存结果不落地', async () => {
    const pending = deferred<CatalogMetadata>()
    const editor = useCatalogMetadata({
      api: makeApi({ saveMetadata: vi.fn(() => pending.promise) }),
    })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })
    editor.draftName.value = '新名字'

    const saving = editor.save()
    editor.stop()
    pending.resolve(record('site', 's1', 4, '新名字'))
    const result = await saving

    expect(result.ok).toBe(false)
    expect(editor.notice.value).toBeNull()
    expect(editor.record.value).toBeNull()
  })
})

describe('资料编辑：本机图标文件', () => {
  it('超过上限的文件在读取前就被拒绝', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    const file = new File([new Uint8Array(262_145)], 'big.png', { type: 'image/png' })
    await editor.chooseIconFile(file)

    expect(editor.fileError.value).toContain('超过')
    expect(editor.draftIconMode.value).toBe('keep')
    expect(editor.draftIconFile.value).toBeNull()
  })

  it('空文件与非 PNG/JPEG 类型同样不读取', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    await editor.chooseIconFile(new File([], 'empty.png', { type: 'image/png' }))
    expect(editor.fileError.value).toContain('空文件')

    await editor.chooseIconFile(new File([PNG_BYTES], 'logo.gif', { type: 'image/gif' }))
    expect(editor.fileError.value).toContain('PNG')
    expect(editor.draftIconFile.value).toBeNull()
  })

  it('文件内容不是真正的 PNG/JPEG 时不进入草稿', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    await editor.chooseIconFile(
      new File([new Uint8Array([0x47, 0x49, 0x46, 0x38])], 'fake.png', { type: 'image/png' }),
    )
    expect(editor.fileError.value).toContain('不是有效的')
    expect(editor.draftIconFile.value).toBeNull()
  })

  it('接受本机 PNG，并只把原始 base64 交给保存请求', async () => {
    const saveMetadata = vi.fn(async (kind, id, input) =>
      record(kind, id, input.expected_version + 1, input.display_name, 'custom'),
    )
    const editor = useCatalogMetadata({ api: makeApi({ saveMetadata }) })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    await editor.chooseIconFile(new File([PNG_BYTES], 'logo.png', { type: 'image/png' }))

    expect(editor.draftIconMode.value).toBe('custom')
    expect(editor.draftIconFile.value?.fileName).toBe('logo.png')
    expect(editor.draftIconFile.value?.byteLength).toBe(PNG_BYTES.length)
    expect(editor.draftIconFile.value?.previewUrl.startsWith('data:image/png;base64,')).toBe(true)

    editor.draftName.value = '新名字'
    await editor.save()

    const sent = saveMetadata.mock.calls[0]![2] as { icon?: Record<string, unknown> }
    expect(sent.icon).toMatchObject({ mode: 'custom', media_type: 'image/png' })
    expect(String(sent.icon?.content_base64)).not.toContain('data:')
    expect(editor.draftIconMode.value).toBe('keep')
    expect(editor.draftIconFile.value).toBeNull()
  })

  it('读取期间换了对象：迟到的文件不覆盖新对象的草稿', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '甲站' })

    const reading = editor.chooseIconFile(new File([PNG_BYTES], 'logo.png', { type: 'image/png' }))
    await editor.open({ kind: 'site', id: 's2', name: '乙站' })
    await reading

    expect(editor.target.value?.id).toBe('s2')
    expect(editor.draftIconFile.value).toBeNull()
    expect(editor.draftIconMode.value).toBe('keep')
  })

  it('读取期间又选了另一张图片：只保留最后一次选择', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    const first = editor.chooseIconFile(new File([PNG_BYTES], 'first.png', { type: 'image/png' }))
    const second = editor.chooseIconFile(new File([JPEG_BYTES], 'second.jpg', { type: 'image/jpeg' }))
    await Promise.all([first, second])

    expect(editor.draftIconFile.value?.fileName).toBe('second.jpg')
    expect(editor.draftIconFile.value?.mediaType).toBe('image/jpeg')
  })

  it('读取期间选择“保留当前”：迟到的文件不恢复自定义模式，也不留下加载状态', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    const reading = editor.chooseIconFile(new File([PNG_BYTES], 'logo.png', { type: 'image/png' }))
    expect(editor.fileReading.value).toBe(true)
    editor.selectIconMode('keep')
    // 失效的读取不能把“正在读取”留在界面上。
    expect(editor.fileReading.value).toBe(false)
    await reading

    expect(editor.draftIconMode.value).toBe('keep')
    expect(editor.draftIconFile.value).toBeNull()
    expect(editor.fileError.value).toBeNull()
  })

  it('读取期间选择“恢复自动”：迟到的文件不覆盖后选的模式', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    const reading = editor.chooseIconFile(new File([JPEG_BYTES], 'logo.jpg', { type: 'image/jpeg' }))
    editor.selectIconMode('automatic')
    await reading

    expect(editor.draftIconMode.value).toBe('automatic')
    expect(editor.draftIconFile.value).toBeNull()
  })

  it('切换模式后，迟到的解析失败文件不留下错误', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })

    // 扩展名是 PNG，内容却是 GIF：读取完成后本来会被判为无效图片。
    const reading = editor.chooseIconFile(
      new File([new Uint8Array([0x47, 0x49, 0x46, 0x38])], 'fake.png', { type: 'image/png' }),
    )
    editor.selectIconMode('automatic')
    await reading

    expect(editor.fileError.value).toBeNull()
    expect(editor.draftIconFile.value).toBeNull()
  })

  it('保存完成后的迟到文件不重新填入自定义图标草稿', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'site', id: 's1', name: '原名' })
    await editor.chooseIconFile(new File([PNG_BYTES], 'first.png', { type: 'image/png' }))
    editor.draftName.value = '新名字'

    // 又选了第二张，但没等读完就保存：本次提交用已落地的第一张。
    const reading = editor.chooseIconFile(new File([JPEG_BYTES], 'second.jpg', { type: 'image/jpeg' }))
    const saved = await editor.save()
    expect(saved.ok).toBe(true)
    await reading

    // 保存回执已经清空草稿；被放弃的旧文件不能把图标模式改回自定义。
    expect(editor.draftIconMode.value).toBe('keep')
    expect(editor.draftIconFile.value).toBeNull()
    expect(editor.fileReading.value).toBe(false)
  })

  it('非站点对象不能选择本机图片', async () => {
    const editor = useCatalogMetadata({ api: makeApi() })
    await editor.open({ kind: 'group', id: 'g1', name: '分组' })

    await editor.chooseIconFile(new File([PNG_BYTES], 'logo.png', { type: 'image/png' }))

    expect(editor.fileError.value).toContain('只有站点')
    expect(editor.draftIconFile.value).toBeNull()
  })
})

describe('资料编辑：data URL 解析', () => {
  it('只接受与媒体类型一致、带填充且文件头匹配的图片', () => {
    expect(parseIconDataUrl('data:image/png;base64,iVBORw0KGgo=', 'image/png')).toMatchObject({
      ok: true,
      byteLength: 8,
    })
    expect(parseIconDataUrl('data:image/jpeg;base64,/9j/4AA=', 'image/jpeg')).toMatchObject({
      ok: true,
    })
    expect(parseIconDataUrl('data:image/jpeg;base64,iVBORw0KGgo=', 'image/jpeg')).toEqual({
      ok: false,
      message: expect.stringContaining('不是有效'),
    })
    expect(parseIconDataUrl('data:image/png;base64,iVBORw0KGgo', 'image/png')).toMatchObject({
      ok: false,
    })
    expect(parseIconDataUrl('data:image/png;base64,', 'image/png')).toMatchObject({ ok: false })
  })
})
