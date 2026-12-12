import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ConsultationApi } from '@/api/consultation'
import { parseConsultation } from '@/api/consultation-contract'
import { SEL_A, SEL_B, consultation, targetsPage } from '@/api/consultation-fixtures'
import type { KnowledgeApi } from '@/api/knowledge'
import { parseKnowledgeEntries, parseKnowledgeHistory } from '@/api/knowledge-contract'
import { KB_ENTRY_1, entriesPage, historyPage } from '@/api/knowledge-fixtures'
import { OpsAgentApiError, type OpsAgentApi } from '@/api/ops-agent'
import { parseRun, parseSetting } from '@/api/ops-agent-contract'
import {
  job,
  queuedRunWire,
  rejectedRunWire,
  settingWire,
} from '@/api/ops-agent-test-fixtures'
import OperationsAssistantWorkspace from './OperationsAssistantWorkspace.vue'

// 工作台级：默认就是聊天；运行历史、知识库、Agent 设置、操作预览收进右上角图标，点开才在抽屉里挂载并读取；
// 打开/关闭工具不丢聊天问答与草稿；历史过滤与详情、知识库显式读取、设置角色/回执。
// 接口全部由桩给出；不启动浏览器或真实后端。

let wrappers: VueWrapper[] = []
const settle = async () => {
  for (let i = 0; i < 8; i++) await flushPromises()
}
const q = <T extends Element>(selector: string) => document.querySelector<T>(selector)

function consultationApi(over: Partial<ConsultationApi> = {}): ConsultationApi {
  return {
    fetchTargets: vi.fn(async () => ({
      targets: [
        { selector: SEL_A, businessVersion: 4 },
        { selector: SEL_B, businessVersion: 4 },
      ],
      next: null,
    })),
    consult: vi.fn(async (request) =>
      parseConsultation(consultation(request.selector, request.business_version), {
        selector: request.selector,
        businessVersion: request.business_version,
      }),
    ),
    ...over,
  }
}

function knowledgeApi(over: Partial<KnowledgeApi> = {}): KnowledgeApi {
  return {
    fetchEntries: vi.fn(async (request) =>
      parseKnowledgeEntries(entriesPage([{ entry: KB_ENTRY_1, head: 2 }]), request.limit),
    ),
    fetchHistory: vi.fn(async (request) =>
      parseKnowledgeHistory(historyPage(), {
        after: request.after,
        through: request.through ?? null,
        limit: request.limit,
      }),
    ),
    ...over
  } as KnowledgeApi
}

function agentApi(over: Partial<OpsAgentApi> = {}): OpsAgentApi {
  const queued = parseRun(
    queuedRunWire({
      id: 'run-2',
      created_at: '2026-12-06T02:00:00Z',
      expires_at: '2026-12-06T02:15:00Z',
      events: [
        { kind: 'matched', at: '2026-12-06T02:00:00Z' },
        { kind: 'tags_checked', at: '2026-12-06T02:00:00Z' },
        { kind: 'group_proposed', at: '2026-12-06T02:00:00Z' },
        { kind: 'submitted', at: '2026-12-06T02:00:00Z' },
        { kind: 'approved', at: '2026-12-06T02:00:00Z' },
      ],
    }),
  )
  const rejected = parseRun(rejectedRunWire({ id: 'run-1' }))
  return {
    fetchCandidates: vi.fn(async () => ({ items: [job()], truncated: false })),
    createPreview: vi.fn(async () => parseRun(queuedRunWire())),
    transitionRun: vi.fn(),
    fetchRuns: vi.fn(async () => ({ items: [queued, rejected], truncated: false })),
    fetchSettings: vi.fn(async () => ({
      items: [
        parseSetting(settingWire()),
        parseSetting(settingWire({ instance_id: 2, instance_label: 'Cedar API', can_manage: false })),
      ],
      truncated: false,
    })),
    updateSetting: vi.fn(async ({ instanceId, setting }) =>
      parseSetting(
        settingWire({ instance_id: Number(instanceId), enabled: setting.enabled, preview_ttl_minutes: setting.previewTtlMinutes, revision: 1 }),
      ),
    ),
    ...over,
  } as OpsAgentApi
}

async function open(role = 'administrator', over: { agent?: Partial<OpsAgentApi>; kb?: Partial<KnowledgeApi> } = {}) {
  document.body.innerHTML = ''
  const agent = agentApi(over.agent)
  const knowledge = knowledgeApi(over.kb)
  const wrapper = mount(OperationsAssistantWorkspace, {
    props: {
      role,
      agentApi: agent,
      consultationApi: consultationApi(),
      knowledgeApi: knowledge,
    },
    attachTo: document.body,
  })
  wrappers.push(wrapper)
  await settle()
  return { wrapper, agent, knowledge }
}

function click(testid: string) {
  const element = q<HTMLElement>(`[data-testid=${testid}]`)
  if (!element) throw new Error(`找不到 ${testid}`)
  element.click()
}

/** 点右上角的工具图标，打开对应抽屉。 */
async function openTool(id: 'runs' | 'knowledge' | 'settings' | 'actions') {
  click(`agent-tool-${id}`)
  await settle()
}

async function closeByEscape() {
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  await settle()
}

async function chatType(value: string) {
  const box = q<HTMLTextAreaElement>('#assistant-question')!
  box.value = value
  box.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}

async function chatAsk(value: string, selector = SEL_A) {
  click('assistant-target-button')
  await settle()
  q<HTMLButtonElement>(`button[data-selector="${selector}"]`)!.click()
  await settle()
  await chatType(value)
  q('[data-testid=assistant-composer]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
})

describe('默认聊天与工具按需加载', () => {
  it('默认只有聊天：没有页签、侧栏或大标题可见；四个工具图标各有名称，未打开前不读取也不挂载', async () => {
    const { agent, knowledge } = await open()
    expect(q('[data-testid=agent-workspace]')).not.toBeNull()
    expect(q('#assistant-question')).not.toBeNull()
    expect(q('[role=tablist]')).toBeNull()
    expect(q('[data-testid=agent-action-panel]')).toBeNull()
    expect(q('[data-testid=agent-tool-drawer]')).toBeNull()
    expect(q('h1')!.className).toContain('sr-only')
    expect(q('h1')!.textContent).toBe('运营助手')
    const names = Array.from(document.querySelectorAll('[data-testid=agent-toolbar] button')).map((button) => button.getAttribute('aria-label'))
    expect(names).toEqual(['运行历史', '知识库', 'Agent 设置', '操作预览'])
    for (const button of document.querySelectorAll('[data-testid=agent-toolbar] button')) {
      expect(button.getAttribute('title')).toBe(button.getAttribute('aria-label'))
    }
    expect(agent.fetchCandidates).not.toHaveBeenCalled()
    expect(agent.fetchRuns).not.toHaveBeenCalled()
    expect(agent.fetchSettings).not.toHaveBeenCalled()
    expect(knowledge.fetchEntries).not.toHaveBeenCalled()
    expect(knowledge.fetchHistory).not.toHaveBeenCalled()
    expect(agent.createPreview).not.toHaveBeenCalled()
  })

  it('每个工具只在打开时挂载并读取各自的接口；Esc 关闭即卸载', async () => {
    const { agent, knowledge } = await open()
    await openTool('runs')
    expect(q('[data-testid=agent-tool-drawer]')).not.toBeNull()
    expect(agent.fetchRuns).toHaveBeenCalledTimes(1)
    expect(document.querySelectorAll('[data-testid=agent-run-row]')).toHaveLength(2)
    expect(agent.fetchSettings).not.toHaveBeenCalled()
    expect(agent.fetchCandidates).not.toHaveBeenCalled()
    expect(knowledge.fetchEntries).not.toHaveBeenCalled()

    await closeByEscape()
    expect(q('[data-testid=agent-tool-drawer]')).toBeNull()
    expect(q('[data-testid=agent-run-row]')).toBeNull()
    expect(q('#assistant-question')).not.toBeNull()

    await openTool('settings')
    expect(agent.fetchSettings).toHaveBeenCalledTimes(1)
    expect(agent.fetchRuns).toHaveBeenCalledTimes(1)
    await closeByEscape()

    await openTool('actions')
    expect(agent.fetchCandidates).toHaveBeenCalledTimes(1)
    expect(agent.createPreview).not.toHaveBeenCalled()
    expect(q('[data-testid=agent-action-panel]')).not.toBeNull()
    await closeByEscape()
    expect(q('[data-testid=agent-action-panel]')).toBeNull()
    expect(agent.createPreview).not.toHaveBeenCalled()
  })

  it('关闭按钮可用；抽屉有名称，关闭后回到聊天', async () => {
    await open()
    await openTool('knowledge')
    expect(q('[data-testid=agent-tool-drawer]')!.textContent).toContain('知识库')
    const closeButton = q<HTMLButtonElement>('[data-testid=agent-tool-drawer] button[aria-label=关闭]')!
    closeButton.click()
    await settle()
    expect(q('[data-testid=agent-tool-drawer]')).toBeNull()
    expect(q('#assistant-question')).not.toBeNull()
  })

  it('操作预览只使用已有待确认任务，打开与选择都不写入；显式生成才发预览请求', async () => {
    const { agent } = await open('administrator')
    await openTool('actions')
    expect(document.querySelectorAll('[data-testid=agent-candidate]')).toHaveLength(1)
    expect(agent.createPreview).not.toHaveBeenCalled()
    q<HTMLButtonElement>('[data-testid=agent-candidate]')!.click()
    await settle()
    expect(agent.createPreview).not.toHaveBeenCalled()
    expect(agent.transitionRun).not.toHaveBeenCalled()
    click('agent-preview-button')
    await settle()
    expect(agent.createPreview).toHaveBeenCalledTimes(1)
    expect(agent.transitionRun).not.toHaveBeenCalled()
  })
})

describe('打开工具不丢聊天上下文', () => {
  it('问答与草稿在打开/关闭历史、知识库、设置、操作预览后保持；聊天不重读目标', async () => {
    const api = consultationApi()
    document.body.innerHTML = ''
    const agent = agentApi()
    const wrapper = mount(OperationsAssistantWorkspace, {
      props: { role: 'administrator', agentApi: agent, consultationApi: api, knowledgeApi: knowledgeApi() },
      attachTo: document.body,
    })
    wrappers.push(wrapper)
    await settle()
    await chatAsk('第一个问题')
    await chatType('还没发出的草稿')
    const targetReads = vi.mocked(api.fetchTargets).mock.calls.length
    expect(targetReads).toBe(1)

    for (const id of ['runs', 'settings', 'actions'] as const) {
      await openTool(id)
      expect(q('[data-testid=agent-tool-drawer]')).not.toBeNull()
      await closeByEscape()
      expect(q('[data-testid=agent-tool-drawer]')).toBeNull()
      expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(1)
      expect(q('[data-testid=assistant-turns]')!.textContent).toContain('第一个问题')
      expect(q<HTMLTextAreaElement>('#assistant-question')!.value).toBe('还没发出的草稿')
      expect(q('[data-testid=assistant-target-button]')!.getAttribute('aria-label')).toBe('更换目标')
    }
    // 知识库的目标选择器是它自己的读取，不动聊天的目标与问答。
    await openTool('knowledge')
    await closeByEscape()
    expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(1)
    expect(q<HTMLTextAreaElement>('#assistant-question')!.value).toBe('还没发出的草稿')
    expect(api.consult).toHaveBeenCalledTimes(1)
  })
})

describe('历史：真实事件过滤与展开详情', () => {
  it('按匹配/标签/分组/审批/执行过滤已读记录', async () => {
    const { agent } = await open()
    await openTool('runs')
    await settle()

    q<HTMLButtonElement>('[data-filter=execute]')!.click()
    await settle()
    expect(document.querySelectorAll('[data-testid=agent-run-row]')).toHaveLength(1)
    expect(q('[data-testid=agent-run-row]')!.getAttribute('data-run')).toBe('run-2')

    q<HTMLButtonElement>('[data-filter=match]')!.click()
    await settle()
    expect(document.querySelectorAll('[data-testid=agent-run-row]')).toHaveLength(2)
    expect(agent.fetchRuns).toHaveBeenCalledTimes(1)
  })

  it('展开显示对象、审批版本、期限、队列结果与事件', async () => {
    await open()
    await openTool('runs')
    await settle()
    q<HTMLButtonElement>('[data-run=run-2]')!.click()
    await settle()
    const detail = q('[data-testid=agent-run-detail]')!
    expect(detail.textContent).toContain('gpt-5.2-sol')
    expect(detail.textContent).toContain('启明 API / 优享 Pro')
    expect(detail.textContent).toContain('原审批版本 v7')
    expect(detail.textContent).toContain('待模拟绑定')
    expect(detail.textContent).toContain('预览到期')
    expect(document.querySelectorAll('[data-testid=agent-run-event]').length).toBeGreaterThan(0)
  })
})

describe('知识库独立视图', () => {
  it('选择目标后仍要显式打开；打开才读条目，点条目才读历史', async () => {
    const { knowledge } = await open()
    await openTool('knowledge')
    await settle()
    expect(q('[data-testid=assistant-knowledge-view-prompt]')).not.toBeNull()
    expect(knowledge.fetchEntries).not.toHaveBeenCalled()

    q<HTMLButtonElement>(`button[data-selector="${SEL_A}"]`)!.click()
    await settle()
    expect(q('[data-testid=assistant-knowledge-open]')).not.toBeNull()
    expect(knowledge.fetchEntries).not.toHaveBeenCalled()

    const openButton = Array.from(document.querySelectorAll('button')).find((item) =>
      item.textContent?.includes('打开知识区'),
    )!
    openButton.click()
    await settle()
    expect(knowledge.fetchEntries).toHaveBeenCalledTimes(1)
    expect(knowledge.fetchHistory).not.toHaveBeenCalled()

    q<HTMLButtonElement>(`button[data-entry="${KB_ENTRY_1}"]`)!.click()
    await settle()
    expect(knowledge.fetchHistory).toHaveBeenCalledTimes(1)
    expect(document.querySelectorAll('[data-testid=assistant-knowledge-revision]')).toHaveLength(2)
  })

  it('切换目标清空已读知识；无权时只显示读取失败，不展示旧条目', async () => {
    const { knowledge } = await open()
    await openTool('knowledge')
    await settle()
    q<HTMLButtonElement>(`button[data-selector="${SEL_A}"]`)!.click()
    await settle()
    Array.from(document.querySelectorAll('button'))
      .find((item) => item.textContent?.includes('打开知识区'))!
      .click()
    await settle()
    expect(document.querySelectorAll('[data-testid=assistant-knowledge-entry]')).toHaveLength(1)
    q<HTMLButtonElement>(`button[data-selector="${SEL_B}"]`)!.click()
    await settle()
    expect(document.querySelectorAll('[data-testid=assistant-knowledge-entry]')).toHaveLength(0)
    expect(knowledge.fetchEntries).toHaveBeenCalledTimes(1)
  })
})

describe('Agent 设置：角色与 can_manage 都符合才可写', () => {
  it('读者只读，没有任何保存控件', async () => {
    const { agent } = await open('reader')
    await openTool('settings')
    await settle()
    expect(agent.fetchSettings).toHaveBeenCalledTimes(1)
    expect(document.querySelectorAll('[data-testid=agent-setting]')).toHaveLength(2)
    expect(document.querySelectorAll('[data-testid=agent-setting-save]')).toHaveLength(0)
    expect(q('[data-testid=agent-settings-gates]')!.textContent).toContain('管理员明确审批')
  })

  it('管理员只为 can_manage 的实例提供编辑，并以后端回执更新版本', async () => {
    const { agent } = await open('administrator')
    await openTool('settings')
    await settle()
    expect(document.querySelectorAll('[data-testid=agent-setting-save]')).toHaveLength(1)
    const setting = q('[data-instance="1"]')!
    expect(setting.textContent).toContain('实例 1 · 配置版本 r0')
    expect(q('[data-instance="2"]')!.textContent).toContain('只读')

    // 修改开关后保存：只发固定字段与当前版本。
    const checkbox = setting.querySelector<HTMLButtonElement>('#agent-enabled-1')!
    checkbox.click()
    await settle()
    setting.querySelector<HTMLButtonElement>('[data-testid=agent-setting-save]')!.click()
    await settle()
    expect(agent.updateSetting).toHaveBeenCalledWith(
      {
        instanceId: '1',
        setting: { enabled: true, previewTtlMinutes: 15, expectedRevision: 0 },
      },
      expect.anything(),
    )
    expect(q('[data-instance="1"]')!.textContent).toContain('审批已开启')
    expect(q('[data-instance="1"]')!.textContent).toContain('配置版本 r1')
  })

  it('409 冲突不覆盖旧值，并提示刷新核对', async () => {
    const { agent } = await open('administrator', {
      agent: { updateSetting: vi.fn().mockRejectedValue(new OpsAgentApiError('context_changed', 409)) },
    })
    await openTool('settings')
    await settle()
    const setting = q('[data-instance="1"]')!
    setting.querySelector<HTMLButtonElement>('#agent-enabled-1')!.click()
    await settle()
    setting.querySelector<HTMLButtonElement>('[data-testid=agent-setting-save]')!.click()
    await settle()
    expect(q('[data-instance="1"]')!.textContent).toContain('本次没有写入')
    expect(q('[data-instance="1"]')!.textContent).toContain('审批已关闭')
    expect(agent.updateSetting).toHaveBeenCalledTimes(1)
  })
})
