import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { OpsAgentApiError, type OpsAgentApi } from '@/api/ops-agent'
import { parseRun } from '@/api/ops-agent-contract'
import {
  awaitingRunWire,
  job,
  previewedRunWire,
  queuedRunWire,
  rejectedRunWire,
} from '@/api/ops-agent-test-fixtures'
import AssistantActionPanel from './AssistantActionPanel.vue'

// 操作预览：显式选择、先预览后提交、管理员在对话框内明确批准/驳回；
// 未批准不写、非管理员无审批入口、未知写结果只读回核对。

let wrappers: VueWrapper[] = []
const settle = async () => {
  for (let i = 0; i < 8; i++) await flushPromises()
}
const q = <T extends Element>(selector: string) => document.querySelector<T>(selector)

function makeApi(over: Partial<OpsAgentApi> = {}): OpsAgentApi {
  return {
    fetchCandidates: vi.fn(async () => ({
      items: [job(), job({ job_id: 'job-2', model_key: 'gpt-5.2-astra' })],
      truncated: false,
    })),
    createPreview: vi.fn(async () => parseRun(previewedRunWire())),
    transitionRun: vi.fn(async ({ action, run }) => {
      if (action === 'submit') return parseRun(awaitingRunWire({ revision: run.revision + 1 }))
      if (action === 'approve') return parseRun(queuedRunWire({ revision: run.revision + 1 }))
      return parseRun(rejectedRunWire({ revision: run.revision + 1 }))
    }),
    fetchRuns: vi.fn(async () => ({ items: [], truncated: false })),
    fetchSettings: vi.fn(async () => ({ items: [], truncated: false })),
    updateSetting: vi.fn(),
    ...over,
  } as OpsAgentApi
}

async function open(api: OpsAgentApi, role = 'administrator') {
  document.body.innerHTML = ''
  const wrapper = mount(AssistantActionPanel, { props: { api, role }, attachTo: document.body })
  wrappers.push(wrapper)
  await settle()
  return wrapper
}

function click(testid: string) {
  const element = q<HTMLButtonElement>(`[data-testid=${testid}]`)
  if (!element) throw new Error(`找不到 ${testid}`)
  element.click()
}

function buttonByText(value: string) {
  const element = Array.from(document.querySelectorAll('button')).find((item) =>
    item.textContent?.includes(value),
  )
  if (!element) throw new Error(`找不到按钮 ${value}`)
  return element
}

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
})

describe('候选与预览', () => {
  it('只读候选，不自动预览；选择后显式生成预览', async () => {
    const api = makeApi()
    await open(api)
    expect(api.fetchCandidates).toHaveBeenCalledTimes(1)
    expect(api.createPreview).not.toHaveBeenCalled()
    expect(document.querySelectorAll('[data-testid=agent-candidate]')).toHaveLength(2)
    expect(q('[data-testid=agent-preview-button]')).not.toBeNull()

    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    expect(q('[data-testid=agent-selected]')!.textContent).toContain('gpt-5.2-sol')
    expect(q('[data-testid=agent-selected]')!.textContent).toContain('codex')
    expect(api.createPreview).not.toHaveBeenCalled()

    click('agent-preview-button')
    await settle()
    expect(api.createPreview).toHaveBeenCalledTimes(1)
    expect(q('[data-testid=agent-status]')!.textContent).toContain('已预览')
    expect(q('[data-testid=agent-expiry]')!.textContent).toContain('服务端有效期')
    expect(api.transitionRun).not.toHaveBeenCalled()
  })

  it('没有候选时明确说明，不生成任务也不发写请求', async () => {
    const api = makeApi({ fetchCandidates: vi.fn(async () => ({ items: [], truncated: false })) })
    await open(api)
    expect(q('[data-testid=agent-candidates-empty]')!.textContent).toContain('不会生成任务')
    expect(q('[data-testid=agent-preview-button]')).toBeNull()
    expect(api.createPreview).not.toHaveBeenCalled()
  })
})

describe('管理员明确审批', () => {
  it('提交后不自动批准；打开对话框看到同一单项范围，取消不写', async () => {
    const api = makeApi()
    await open(api)
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    click('agent-preview-button')
    await settle()
    click('agent-submit-button')
    await settle()
    expect(api.transitionRun).toHaveBeenCalledTimes(1)
    expect(q('[data-testid=agent-status]')!.textContent).toContain('待管理员审批')

    click('agent-approval-button')
    await settle()
    const dialog = q('[data-testid=agent-approval-dialog]')!
    expect(dialog.textContent).toContain('单项任务')
    expect(dialog.textContent).toContain('gpt-5.2-sol')
    expect(dialog.textContent).toContain('启明 API / 优享 Pro')
    expect(dialog.textContent).toContain('模拟绑定队列任务')
    buttonByText('取消').click()
    await settle()
    expect(api.transitionRun).toHaveBeenCalledTimes(1)
    expect(q('[data-testid=agent-approval-dialog]')).toBeNull()
  })

  it('只有点“批准并排队”才写；成功后显示待模拟绑定，不写成已分配', async () => {
    const api = makeApi()
    await open(api)
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    click('agent-preview-button')
    await settle()
    click('agent-submit-button')
    await settle()
    click('agent-approval-button')
    await settle()

    click('agent-approve')
    await settle()
    const transition = vi.mocked(api.transitionRun)
    expect(transition).toHaveBeenCalledTimes(2)
    expect(transition.mock.calls[1]![0]).toMatchObject({ action: 'approve' })
    expect(q('[data-testid=agent-status]')!.textContent).toContain('已批准 · 待模拟绑定')
    expect(q('[data-testid=agent-binding]')!.textContent).toContain('模拟绑定队列任务')
    const text = document.body.textContent ?? ''
    for (const word of ['已分配', '已同步', '已执行']) expect(text).not.toContain(word)
    expect(q('[data-testid=agent-approval-dialog]')).toBeNull()
  })

  it('驳回需要明确点击，并显示服务端驳回状态', async () => {
    const api = makeApi()
    await open(api)
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    click('agent-preview-button')
    await settle()
    click('agent-submit-button')
    await settle()
    click('agent-approval-button')
    await settle()
    click('agent-reject')
    await settle()
    expect(api.transitionRun).toHaveBeenLastCalledWith(
      { run: expect.objectContaining({ status: 'awaiting_approval' }), action: 'reject' },
      expect.anything(),
    )
    expect(q('[data-testid=agent-status]')!.textContent).toContain('已驳回')
  })

  it('非管理员提交后只看到等待提示，没有批准或驳回按钮', async () => {
    const api = makeApi()
    await open(api, 'reader')
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    click('agent-preview-button')
    await settle()
    click('agent-submit-button')
    await settle()
    expect(q('[data-testid=agent-waiting]')!.textContent).toContain('等待管理员审批')
    expect(q('[data-testid=agent-approval-button]')).toBeNull()
    expect(q('[data-testid=agent-approve]')).toBeNull()
  })
})

describe('过期、冲突与未知结果', () => {
  it('服务端过期提示不能继续，保留运行供核对', async () => {
    const api = makeApi({
      transitionRun: vi.fn().mockRejectedValue(new OpsAgentApiError('expired', 409)),
    })
    await open(api)
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    click('agent-preview-button')
    await settle()
    click('agent-submit-button')
    await settle()
    expect(q('[data-testid=agent-stale]')!.textContent).toContain('预览已过期')
    expect(q('[data-testid=agent-status]')!.textContent).toContain('已预览')
  })

  it('上下文变化清掉旧运行，只提供重新选择或重新预览', async () => {
    const api = makeApi({
      transitionRun: vi.fn().mockRejectedValue(new OpsAgentApiError('context_changed', 409)),
    })
    await open(api)
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    click('agent-preview-button')
    await settle()
    click('agent-submit-button')
    await settle()
    expect(q('[data-testid=agent-stale]')!.textContent).toContain('请重新读取并预览')
    expect(q('[data-testid=agent-status]')).toBeNull()
  })

  it('未知写结果提示读取历史核对，不重试；历史找到后显示服务端状态', async () => {
    const api = makeApi({
      transitionRun: vi.fn().mockRejectedValue(new OpsAgentApiError('unknown_write')),
      fetchRuns: vi.fn(async () => ({
        items: [parseRun(awaitingRunWire())],
        truncated: false,
      })),
    })
    await open(api)
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    click('agent-preview-button')
    await settle()
    click('agent-submit-button')
    await settle()
    expect(q('[data-testid=agent-unknown]')!.textContent).toContain('读取运行历史核对')
    click('agent-reconcile')
    await settle()
    expect(api.fetchRuns).toHaveBeenCalledTimes(1)
    expect(q('[data-testid=agent-status]')!.textContent).toContain('待管理员审批')
  })
})
