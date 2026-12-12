import { describe, expect, it, vi } from 'vitest'
import { CatalogApiError, type CatalogMetadata } from '@/api/catalog'
import type { ManualCreateApi } from '@/api/catalog-manual'
import type { ManualCreated } from '@/lib/catalog-manual-create'
import { useCatalogManualCreate } from './useCatalogManualCreate'

// 手动新增状态机：显式读父级版本、拒绝重复提交、失败保留草稿、迟到结果丢弃。

function parentRecord(kind: 'site' | 'group', id: string, version: number): CatalogMetadata {
  return kind === 'site'
    ? { id, kind, version, display_name: '父级', icon_mode: 'automatic' }
    : { id, kind, version, display_name: '父级' }
}

function createdFor(
  kind: 'group' | 'line',
  parentId: string,
  input: { expected_parent_version: number; stable_key: string; display_name: string },
  id = 'n1',
): ManualCreated {
  return {
    kind,
    id,
    parent_id: parentId,
    parent_version: input.expected_parent_version,
    stable_key: input.stable_key,
    display_name: input.display_name,
    version: 1,
    listed: false,
  }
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

function makeApi(overrides: Partial<ManualCreateApi> = {}): ManualCreateApi {
  return {
    fetchParent: vi.fn(async (kind, id) => parentRecord(kind as 'site' | 'group', id, 3)),
    createManual: vi.fn(async (kind, parentId, input) => createdFor(kind, parentId, input)),
    ...overrides,
  }
}

const linesTarget = { kind: 'line' as const, parentId: 'g1', parentName: '分组一' }
const groupTarget = { kind: 'group' as const, parentId: 's1', parentName: '站点一' }

async function readyEditor(api: ManualCreateApi, target = linesTarget) {
  const editor = useCatalogManualCreate({ api })
  await editor.open(target)
  editor.draftKey.value = 'vendor/model-v2'
  editor.draftName.value = '对话模型'
  return editor
}

describe('手动新增：打开与父级版本', () => {
  it('线路读分组版本、分组读站点版本，打开时不提交也不预取别的东西', async () => {
    const api = makeApi()
    const lines = useCatalogManualCreate({ api })
    await lines.open(linesTarget)
    expect(api.fetchParent).toHaveBeenCalledWith('group', 'g1', expect.anything())
    const groups = useCatalogManualCreate({ api })
    await groups.open(groupTarget)
    expect(api.fetchParent).toHaveBeenCalledWith('site', 's1', expect.anything())
    expect(api.fetchParent).toHaveBeenCalledTimes(2)
    expect(api.createManual).not.toHaveBeenCalled()
    expect(lines.parent.value?.version).toBe(3)
    expect(lines.phase.value).toBe('ready')
  })

  it('父级回执错对象、错类型或版本不可用时不进入可提交状态', async () => {
    for (const bad of [
      parentRecord('group', 'g9', 3),
      parentRecord('site', 'g1', 3),
      parentRecord('group', 'g1', 0),
    ]) {
      const editor = useCatalogManualCreate({
        api: makeApi({ fetchParent: vi.fn(async () => bad) }),
      })
      await editor.open(linesTarget)
      expect(editor.phase.value).toBe('error')
      expect(editor.parent.value).toBeNull()
      expect(editor.canSubmit.value).toBe(false)
    }
  })

  it('读取失败时无法提交，也不猜一个版本', async () => {
    const api = makeApi({ fetchParent: vi.fn().mockRejectedValue(new CatalogApiError('network')) })
    const editor = useCatalogManualCreate({ api })
    await editor.open(linesTarget)
    editor.draftKey.value = 'k'
    editor.draftName.value = '名'
    expect(editor.phase.value).toBe('error')
    expect((await editor.submit()).ok).toBe(false)
    expect(api.createManual).not.toHaveBeenCalled()
  })
})

describe('手动新增：提交与重复提交', () => {
  it('带上读到的父级版本提交，成功后只宣告一次已创建', async () => {
    const api = makeApi()
    const editor = await readyEditor(api)
    const result = await editor.submit()
    expect(result.ok).toBe(true)
    expect(api.createManual).toHaveBeenCalledWith(
      'line',
      'g1',
      { expected_parent_version: 3, stable_key: 'vendor/model-v2', display_name: '对话模型' },
      expect.anything(),
    )
    expect(editor.created.value).toMatchObject({ id: 'n1', listed: false, version: 1 })
    expect(editor.notice.value).toContain('未上架')
    // 已创建后同一草稿不能再次提交。
    expect(editor.canSubmit.value).toBe(false)
    expect((await editor.submit()).ok).toBe(false)
    expect(api.createManual).toHaveBeenCalledTimes(1)
  })

  it('提交进行中拒绝重复提交', async () => {
    const pending = deferred<ManualCreated>()
    const api = makeApi({ createManual: vi.fn(() => pending.promise) })
    const editor = await readyEditor(api)
    const first = editor.submit()
    expect(editor.saving.value).toBe(true)
    expect(editor.canSubmit.value).toBe(false)
    expect((await editor.submit()).ok).toBe(false)
    expect(api.createManual).toHaveBeenCalledTimes(1)
    pending.resolve(
      createdFor('line', 'g1', {
        expected_parent_version: 3,
        stable_key: 'vendor/model-v2',
        display_name: '对话模型',
      }),
    )
    expect((await first).ok).toBe(true)
  })

  it('草稿不合格时不发请求', async () => {
    const api = makeApi()
    const editor = await readyEditor(api)
    editor.draftKey.value = ' vendor'
    expect(editor.canSubmit.value).toBe(false)
    expect((await editor.submit()).ok).toBe(false)
    editor.draftKey.value = 'vendor'
    editor.draftName.value = '\t'
    expect((await editor.submit()).ok).toBe(false)
    expect(api.createManual).not.toHaveBeenCalled()
  })

  it('注入客户端返回对不上的回执时，不宣告已创建，按结果未知阻止再提交', async () => {
    const api = makeApi({
      createManual: vi.fn(async (kind, parentId, input) => ({
        ...createdFor(kind, parentId, input),
        listed: true as unknown as false,
      })),
    })
    const editor = await readyEditor(api)
    const result = await editor.submit()
    expect(result.ok).toBe(false)
    expect(editor.created.value).toBeNull()
    expect(editor.block.value).toBe('unknown')
    expect(editor.draftKey.value).toBe('vendor/model-v2')
  })
})

describe('手动新增：拒绝、未知与显式重读', () => {
  it.each([
    ['conflict', new CatalogApiError('conflict', 409), 'conflict'],
    ['forbidden', new CatalogApiError('forbidden', 403), 'denied'],
    ['not_found', new CatalogApiError('not_found', 404), 'missing'],
    ['network', new CatalogApiError('network'), 'unknown'],
    ['timeout', new CatalogApiError('timeout'), 'unknown'],
    ['5xx', new CatalogApiError('failed', 500), 'unknown'],
    ['invalid_response', new CatalogApiError('invalid_response', 201), 'unknown'],
  ])('%s 保留草稿并阻止再提交，不自动重发', async (_name, error, expected) => {
    const api = makeApi({ createManual: vi.fn().mockRejectedValue(error) })
    const editor = await readyEditor(api)
    expect((await editor.submit()).ok).toBe(false)
    expect(editor.block.value).toBe(expected)
    expect(editor.created.value).toBeNull()
    expect(editor.draftKey.value).toBe('vendor/model-v2')
    expect(editor.draftName.value).toBe('对话模型')
    expect(editor.submitted.value).toMatchObject({ expected_parent_version: 3 })
    expect(editor.canSubmit.value).toBe(false)
    expect((await editor.submit()).ok).toBe(false)
    expect(api.createManual).toHaveBeenCalledTimes(1)
    expect(api.fetchParent).toHaveBeenCalledTimes(1)
  })

  it('422 保留草稿并显示错误，改正后可以再提交', async () => {
    const api = makeApi({
      createManual: vi
        .fn()
        .mockRejectedValueOnce(new CatalogApiError('invalid', 422))
        .mockImplementation(async (kind, parentId, input) => createdFor(kind, parentId, input)),
    })
    const editor = await readyEditor(api)
    expect((await editor.submit()).ok).toBe(false)
    expect(editor.block.value).toBeNull()
    expect(editor.saveError.value).toBeInstanceOf(CatalogApiError)
    expect(editor.draftKey.value).toBe('vendor/model-v2')
    expect((await editor.submit()).ok).toBe(true)
  })

  it('显式重读只换父级版本、保留草稿；未知结果的提示说明重读不能证明成功', async () => {
    const fetchParent = vi
      .fn()
      .mockResolvedValueOnce(parentRecord('group', 'g1', 3))
      .mockResolvedValueOnce(parentRecord('group', 'g1', 4))
    const api = makeApi({
      fetchParent,
      createManual: vi
        .fn()
        .mockRejectedValueOnce(new CatalogApiError('timeout'))
        .mockImplementation(async (kind, parentId, input) => createdFor(kind, parentId, input)),
    })
    const editor = await readyEditor(api)
    await editor.submit()
    expect(editor.block.value).toBe('unknown')

    await editor.reload()
    expect(editor.parent.value?.version).toBe(4)
    expect(editor.block.value).toBeNull()
    expect(editor.draftKey.value).toBe('vendor/model-v2')
    expect(editor.created.value).toBeNull()
    expect(editor.notice.value).toContain('不能证明')
    // 重读后由管理员显式再提交，这次带新版本。
    expect((await editor.submit()).ok).toBe(true)
    expect(api.createManual).toHaveBeenLastCalledWith(
      'line',
      'g1',
      { expected_parent_version: 4, stable_key: 'vendor/model-v2', display_name: '对话模型' },
      expect.anything(),
    )
  })

  it('重读失败时保留阻止状态与草稿', async () => {
    const api = makeApi({
      fetchParent: vi
        .fn()
        .mockResolvedValueOnce(parentRecord('group', 'g1', 3))
        .mockRejectedValueOnce(new CatalogApiError('network')),
      createManual: vi.fn().mockRejectedValue(new CatalogApiError('conflict', 409)),
    })
    const editor = await readyEditor(api)
    await editor.submit()
    await editor.reload()
    expect(editor.reloadError.value).toBeInstanceOf(CatalogApiError)
    expect(editor.block.value).toBe('conflict')
    expect(editor.canSubmit.value).toBe(false)
  })
})

describe('手动新增：迟到结果隔离', () => {
  const input = { expected_parent_version: 3, stable_key: 'vendor/model-v2', display_name: '对话模型' }

  it('关闭后迟到的成功回执不落地', async () => {
    const pending = deferred<ManualCreated>()
    const editor = await readyEditor(makeApi({ createManual: vi.fn(() => pending.promise) }))
    const submitting = editor.submit()
    editor.reset()
    pending.resolve(createdFor('line', 'g1', input))
    expect((await submitting).ok).toBe(false)
    expect(editor.created.value).toBeNull()
    expect(editor.saving.value).toBe(false)
    expect(editor.phase.value).toBe('idle')
  })

  it('换了父级后，旧父级迟到的回执与错误都不落地', async () => {
    const pending = deferred<ManualCreated>()
    const api = makeApi({ createManual: vi.fn(() => pending.promise) })
    const editor = await readyEditor(api)
    const submitting = editor.submit()
    await editor.open({ kind: 'line', parentId: 'g2', parentName: '分组二' })
    pending.resolve(createdFor('line', 'g1', input))
    expect((await submitting).ok).toBe(false)
    expect(editor.created.value).toBeNull()
    expect(editor.target.value?.parentId).toBe('g2')
    expect(editor.draftKey.value).toBe('')

    const failing = deferred<ManualCreated>()
    const api2 = makeApi({ createManual: vi.fn(() => failing.promise) })
    const second = await readyEditor(api2)
    const again = second.submit()
    second.reset()
    failing.reject(new CatalogApiError('conflict', 409))
    await again
    expect(second.block.value).toBeNull()
    expect(second.saveError.value).toBeNull()
  })

  it('卸载（stop）后迟到的读取与提交都不再落地', async () => {
    const pendingLoad = deferred<CatalogMetadata>()
    const loading = useCatalogManualCreate({
      api: makeApi({ fetchParent: vi.fn(() => pendingLoad.promise) }),
    })
    const opening = loading.open(linesTarget)
    loading.stop()
    pendingLoad.resolve(parentRecord('group', 'g1', 3))
    await opening
    expect(loading.parent.value).toBeNull()
    expect(loading.phase.value).toBe('idle')

    const pending = deferred<ManualCreated>()
    const editor = await readyEditor(makeApi({ createManual: vi.fn(() => pending.promise) }))
    const submitting = editor.submit()
    editor.stop()
    pending.resolve(createdFor('line', 'g1', input))
    await submitting
    expect(editor.created.value).toBeNull()
    expect((await editor.open(linesTarget), editor.phase.value)).toBe('idle')
  })

  it('先发的父级读取晚于后发的读取到达时，不覆盖后选父级', async () => {
    const first = deferred<CatalogMetadata>()
    const second = deferred<CatalogMetadata>()
    const fetchParent = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const editor = useCatalogManualCreate({ api: makeApi({ fetchParent }) })
    const a = editor.open(linesTarget)
    const b = editor.open({ kind: 'line', parentId: 'g2', parentName: '分组二' })
    second.resolve(parentRecord('group', 'g2', 7))
    await b
    first.resolve(parentRecord('group', 'g1', 9))
    await a
    expect(editor.parent.value).toMatchObject({ id: 'g2', version: 7 })
  })
})
