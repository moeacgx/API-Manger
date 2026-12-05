import { describe, expect, it, vi } from 'vitest'
import { OpsAgentApiError, type OpsAgentApi } from '@/api/ops-agent'
import { parseRun } from '@/api/ops-agent-contract'
import {
  awaitingRunWire,
  job,
  previewedRunWire,
  queuedRunWire,
  rejectedRunWire,
} from '@/api/ops-agent-test-fixtures'
import { useAgentPreview } from './useAgentPreview'

// 操作预览状态机：只接受候选、先预览再提交、未知写结果不重试、读回历史核对。

function api(over: Partial<OpsAgentApi> = {}): OpsAgentApi {
  return {
    fetchCandidates: vi.fn(async () => ({ items: [job()], truncated: false })),
    createPreview: vi.fn(async () => parseRun(previewedRunWire())),
    transitionRun: vi.fn(async ({ action }) => {
      if (action === 'submit') return parseRun(awaitingRunWire())
      if (action === 'approve') return parseRun(queuedRunWire())
      return parseRun(rejectedRunWire())
    }),
    fetchRuns: vi.fn(async () => ({ items: [], truncated: false })),
    fetchSettings: vi.fn(async () => ({ items: [], truncated: false })),
    updateSetting: vi.fn(),
    ...over,
  } as OpsAgentApi
}

async function setup(over: Partial<OpsAgentApi> = {}) {
  const stub = api(over)
  const controller = useAgentPreview({ api: stub, autoLoad: false })
  await controller.loadCandidates()
  return { stub, controller }
}

describe('候选与选择', () => {
  it('只接受本次列表里的任务；切换选中清空运行', async () => {
    const { controller } = await setup({
      fetchCandidates: vi.fn(async () => ({
        items: [job(), job({ job_id: 'job-2', model_key: 'gpt-5.2-astra' })],
        truncated: false,
      })),
    })
    expect(controller.candidates.value.items).toHaveLength(2)
    controller.select('missing')
    expect(controller.selected.value).toBeNull()
    controller.select('job-1')
    expect(controller.selected.value?.jobId).toBe('job-1')
    await controller.preview()
    expect(controller.run.value?.status).toBe('previewed')
    controller.select('job-2')
    expect(controller.run.value).toBeNull()
    expect(controller.write.value.phase).toBe('idle')
  })

  it('403 清空候选与运行但保留可读提示', async () => {
    const { controller } = await setup({
      fetchCandidates: vi.fn().mockRejectedValue(new OpsAgentApiError('forbidden')),
    })
    expect(controller.candidates.value.phase).toBe('error')
    expect(controller.selected.value).toBeNull()
    expect(controller.write.value.notice).toBe('forbidden')
  })
})

describe('先预览再提交，不自动写入', () => {
  it('选择任务不会写；预览、提交、批准各一次', async () => {
    const { stub, controller } = await setup()
    controller.select('job-1')
    expect(stub.createPreview).not.toHaveBeenCalled()
    await controller.preview()
    expect(stub.createPreview).toHaveBeenCalledTimes(1)
    expect(controller.run.value?.status).toBe('previewed')
    expect(stub.transitionRun).not.toHaveBeenCalled()

    await controller.submit()
    expect(stub.transitionRun).toHaveBeenCalledWith(
      { run: expect.objectContaining({ status: 'previewed' }), action: 'submit' },
      expect.anything(),
    )
    expect(controller.run.value?.status).toBe('awaiting_approval')

    await controller.approve()
    expect(controller.run.value?.status).toBe('queued')
    expect(controller.run.value?.bindingStatus).toBe('queued')
    expect(controller.run.value?.approvalVersion).toBe(7)
  })

  it('驳回保留服务端版本', async () => {
    const { controller } = await setup()
    controller.select('job-1')
    await controller.preview()
    await controller.submit()
    await controller.reject()
    expect(controller.run.value?.status).toBe('rejected')
    expect(controller.run.value?.bindingStatus).toBeNull()
  })
})

describe('过期、冲突与未知结果', () => {
  it('409 expired 保留运行但提示不能继续', async () => {
    const { controller } = await setup({
      transitionRun: vi.fn().mockRejectedValue(new OpsAgentApiError('expired', 409)),
    })
    controller.select('job-1')
    await controller.preview()
    await controller.submit()
    expect(controller.write.value.notice).toBe('expired')
    expect(controller.run.value?.status).toBe('previewed')
  })

  it('409 context_changed 清掉旧运行并要求重新预览', async () => {
    const { controller } = await setup({
      transitionRun: vi.fn().mockRejectedValue(new OpsAgentApiError('context_changed', 409)),
    })
    controller.select('job-1')
    await controller.preview()
    await controller.submit()
    expect(controller.write.value.notice).toBe('context_changed')
    expect(controller.run.value).toBeNull()
  })

  it('未知写结果不重试，读回历史找到同一条后更新为服务端状态', async () => {
    const awaiting = parseRun(awaitingRunWire())
    const transitionRun = vi.fn().mockRejectedValue(new OpsAgentApiError('unknown_write'))
    const fetchRuns = vi.fn(async () => ({ items: [awaiting], truncated: false }))
    const { controller } = await setup({ transitionRun, fetchRuns })
    controller.select('job-1')
    await controller.preview()
    await controller.submit()
    expect(controller.write.value.phase).toBe('unknown')
    // 未知结果期间再点写操作不会发请求。
    await controller.submit()
    expect(transitionRun).toHaveBeenCalledTimes(1)

    await controller.reconcile()
    expect(fetchRuns).toHaveBeenCalledTimes(1)
    expect(controller.run.value?.status).toBe('awaiting_approval')
    expect(controller.write.value.phase).toBe('ready')
  })

  it('未知预览只在历史中恰好一条同任务新预览时采用；找不到保持未确认', async () => {
    const previewed = parseRun(previewedRunWire())
    const createPreview = vi.fn().mockRejectedValue(new OpsAgentApiError('unknown_write'))
    const fetchRuns = vi.fn(async () => ({ items: [previewed], truncated: false }))
    const { controller } = await setup({ createPreview, fetchRuns })
    controller.select('job-1')
    await controller.preview()
    expect(controller.write.value.phase).toBe('unknown')
    expect(controller.run.value).toBeNull()
    await controller.reconcile()
    expect(controller.run.value?.id).toBe('run-1')
    expect(controller.write.value.phase).toBe('ready')

    const second = await setup({
      createPreview: vi.fn().mockRejectedValue(new OpsAgentApiError('unknown_write')),
      fetchRuns: vi.fn(async () => ({ items: [], truncated: false })),
    })
    second.controller.select('job-1')
    await second.controller.preview()
    await second.controller.reconcile()
    expect(second.controller.run.value).toBeNull()
    expect(second.controller.write.value.phase).toBe('unknown')
  })
})

describe('迟到响应与清理', () => {
  it('页面停用后，旧候选/预览响应不落回界面', async () => {
    let release: (value: { items: ReturnType<typeof job>[]; truncated: boolean }) => void = () => {}
    const fetchCandidates = vi.fn(
      () => new Promise<{ items: ReturnType<typeof job>[]; truncated: boolean }>((resolve) => {
        release = resolve
      }),
    )
    const controller = useAgentPreview({ api: api({ fetchCandidates }), autoLoad: false })
    const pending = controller.loadCandidates()
    controller.reset()
    release({ items: [job()], truncated: false })
    await pending
    expect(controller.candidates.value.items).toHaveLength(0)
    expect(controller.candidates.value.phase).toBe('idle')
  })

  it('重新选择任务时，上一项迟到的预览不覆盖新选择', async () => {
    let release: (value: ReturnType<typeof parseRun>) => void = () => {}
    const createPreview = vi.fn(
      () => new Promise<ReturnType<typeof parseRun>>((resolve) => {
        release = resolve
      }),
    )
    const { controller } = await setup({ createPreview })
    controller.select('job-1')
    const pending = controller.preview()
    controller.clearSelection()
    release(parseRun(previewedRunWire()))
    await pending
    expect(controller.run.value).toBeNull()
  })
})
