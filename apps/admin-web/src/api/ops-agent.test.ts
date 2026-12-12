import { afterEach, describe, expect, it, vi } from 'vitest'
import { createPreview, fetchCandidates, fetchRuns, fetchSettings, transitionRun, updateSetting } from './ops-agent'
import { OpsAgentApiError } from './ops-agent-contract'
import {
  awaitingRunWire,
  job,
  jobWire,
  previewedRunWire,
  queuedRunWire,
  settingWire,
} from './ops-agent-test-fixtures'

// 受控 fetch：核对同源请求、严格成功状态、固定请求体、结果未知与不自动重试。

let calls: Array<{ url: string; init?: RequestInit }> = []

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

function stub(handler: () => Response | Promise<Response>) {
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init })
    return handler()
  })
  vi.stubGlobal('fetch', fetchImpl)
  return fetchImpl
}

afterEach(() => {
  calls = []
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('读取候选、历史与设置', () => {
  it('候选只发同源 GET，不带 Authorization，并严格解析', async () => {
    stub(() => json({ items: [jobWire()], truncated: false }))
    const page = await fetchCandidates()
    expect(page.items).toHaveLength(1)
    expect(calls).toHaveLength(1)
    expect(calls[0]!.url).toBe('/api/v1/ops/agent/candidates')
    expect(calls[0]!.init?.method).toBe('GET')
    expect(calls[0]!.init?.credentials).toBe('same-origin')
    expect(new Headers(calls[0]!.init?.headers).get('authorization')).toBeNull()
  })

  it('历史与设置读取只接受 200；403 作为权限错误返回', async () => {
    stub(() => json({ items: [queuedRunWire()], truncated: true }))
    const runs = await fetchRuns()
    expect(runs.truncated).toBe(true)

    calls = []
    stub(() => json({ items: [settingWire()], truncated: false }))
    const settings = await fetchSettings()
    expect(settings.items[0]!.instanceId).toBe('1')

    calls = []
    stub(() => json({ error: { code: 'forbidden', message: 'x' } }, 403))
    await expect(fetchSettings()).rejects.toMatchObject({ kind: 'forbidden' })
    expect(calls).toHaveLength(1)
  })

  it('成功状态码不符时不显示部分内容', async () => {
    stub(() => json({ items: [], truncated: false }, 201))
    await expect(fetchRuns()).rejects.toMatchObject({ kind: 'invalid_response' })
  })
})

describe('预览写入', () => {
  it('只发 {job_id}，接受 201 并核对同一任务与 previewed 阶段', async () => {
    stub(() => json(previewedRunWire(), 201))
    const result = await createPreview(job())
    expect(result.status).toBe('previewed')
    expect(calls).toHaveLength(1)
    expect(calls[0]!.init?.method).toBe('POST')
    expect(JSON.parse(String(calls[0]!.init?.body))).toEqual({ job_id: 'job-1' })
    expect(calls[0]!.init?.credentials).toBe('same-origin')
  })

  it('返回 200、任务不符或阶段不符都按“结果未知”，且不重试', async () => {
    stub(() => json(previewedRunWire(), 200))
    await expect(createPreview(job())).rejects.toMatchObject({ kind: 'unknown_write' })
    expect(calls).toHaveLength(1)

    calls = []
    stub(() => json(previewedRunWire({ job: jobWire({ job_id: 'job-other' }) }), 201))
    await expect(createPreview(job())).rejects.toMatchObject({ kind: 'unknown_write' })
    expect(calls).toHaveLength(1)

    calls = []
    stub(() => json(awaitingRunWire(), 201))
    await expect(createPreview(job())).rejects.toMatchObject({ kind: 'unknown_write' })
    expect(calls).toHaveLength(1)
  })

  it('固定错误码分别映射为过期、上下文变化、权限与未开通', async () => {
    const cases: Array<[number, string, string]> = [
      [409, 'expired', 'expired'],
      [409, 'context_changed', 'context_changed'],
      [403, 'forbidden', 'forbidden'],
      [422, 'invalid_input', 'invalid_input'],
      [503, 'agent_unavailable', 'unavailable'],
    ]
    for (const [status, code, kind] of cases) {
      calls = []
      stub(() => json({ error: { code, message: 'x' } }, status))
      await expect(createPreview(job())).rejects.toMatchObject({ kind })
      expect(calls).toHaveLength(1)
    }
  })

  it('网络中断按“结果未知”处理，不自动重试', async () => {
    const fetchImpl = vi.fn(async () => {
      throw new Error('network down')
    })
    vi.stubGlobal('fetch', fetchImpl)
    await expect(createPreview(job())).rejects.toMatchObject({ kind: 'unknown_write' })
    expect(fetchImpl).toHaveBeenCalledTimes(1)
  })
})

describe('审批 transition', () => {
  it('只发 {action,expected_revision}，接受 200 的下一修订版本', async () => {
    stub(() => json(awaitingRunWire(), 200))
    const previewed = (await import('./ops-agent-contract')).parseRun(previewedRunWire())
    const result = await transitionRun({ run: previewed, action: 'submit' })
    expect(result.status).toBe('awaiting_approval')
    expect(JSON.parse(String(calls[0]!.init?.body))).toEqual({ action: 'submit', expected_revision: 1 })
    expect(calls[0]!.url).toBe('/api/v1/ops/agent/runs/run-1/transition')
  })

  it('409 保留上下文变化；5xx 与版本不符按未知结果，均不重试', async () => {
    const previewed = (await import('./ops-agent-contract')).parseRun(previewedRunWire())
    calls = []
    stub(() => json({ error: { code: 'context_changed', message: 'x' } }, 409))
    await expect(transitionRun({ run: previewed, action: 'submit' })).rejects.toMatchObject({
      kind: 'context_changed',
    })
    expect(calls).toHaveLength(1)

    calls = []
    stub(() => json({ error: { code: 'oops', message: 'x' } }, 504))
    await expect(transitionRun({ run: previewed, action: 'submit' })).rejects.toMatchObject({
      kind: 'unknown_write',
    })
    expect(calls).toHaveLength(1)

    calls = []
    stub(() => json(awaitingRunWire({ revision: 1 }), 200))
    await expect(transitionRun({ run: previewed, action: 'submit' })).rejects.toMatchObject({
      kind: 'unknown_write',
    })
    expect(calls).toHaveLength(1)
  })
})

describe('设置写入', () => {
  it('PUT 固定字段并以回执更新', async () => {
    stub(() => json(settingWire({ enabled: true, preview_ttl_minutes: 30, revision: 1 })))
    const receipt = await updateSetting({
      instanceId: '1',
      setting: { enabled: true, previewTtlMinutes: 30, expectedRevision: 0 },
    })
    expect(receipt.revision).toBe(1)
    expect(calls[0]!.init?.method).toBe('PUT')
    expect(calls[0]!.url).toBe('/api/v1/ops/agent/settings/1')
    expect(JSON.parse(String(calls[0]!.init?.body))).toEqual({
      enabled: true,
      preview_ttl_minutes: 30,
      expected_revision: 0,
    })
  })

  it('冲突与未知回执不当作成功', async () => {
    calls = []
    stub(() => json({ error: { code: 'context_changed', message: 'x' } }, 409))
    await expect(
      updateSetting({ instanceId: '1', setting: { enabled: true, previewTtlMinutes: 30, expectedRevision: 0 } }),
    ).rejects.toMatchObject({ kind: 'context_changed' })

    calls = []
    stub(() => json(settingWire({ enabled: true, preview_ttl_minutes: 30, revision: 2 })))
    await expect(
      updateSetting({ instanceId: '1', setting: { enabled: true, previewTtlMinutes: 30, expectedRevision: 0 } }),
    ).rejects.toMatchObject({ kind: 'unknown_write' })
    expect(calls).toHaveLength(1)
    expect(OpsAgentApiError.name).toBe('OpsAgentApiError')
  })
})
