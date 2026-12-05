import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ConsultationApi } from '@/api/consultation'
import { ConsultationApiError, parseConsultation } from '@/api/consultation-contract'
import { SEL_A, SEL_B, consultation, history, historyAvailable, targetsPage } from '@/api/consultation-fixtures'
import type { KnowledgeApi } from '@/api/knowledge'
import { KnowledgeApiError, parseKnowledgeEntries, parseKnowledgeHistory } from '@/api/knowledge-contract'
import {
  KB_ENTRY_1,
  KB_ENTRY_2,
  assessment,
  details,
  entriesPage,
  evidence,
  historyPage,
  revision,
} from '@/api/knowledge-fixtures'
import OperationsAssistantPage from './OperationsAssistantPage.vue'

// 页面级：目标选择、真实结构与各状态渲染、点击建议不产生写入、失败不把旧答案当新结果。
// 没有真实后端或浏览器；接口全部由桩给出。

let wrappers: VueWrapper[] = []
const settle = async () => {
  for (let i = 0; i < 6; i++) await flushPromises()
}
const text = () => document.body.textContent ?? ''
const q = <T extends Element>(selector: string) => document.querySelector<T>(selector)

function makeApi(overrides: Record<string, unknown> = {}, over: Partial<ConsultationApi> = {}): ConsultationApi {
  return {
    fetchTargets: vi.fn(async () => ({
      targets: [{ selector: SEL_A, businessVersion: 4 }, { selector: SEL_B, businessVersion: 4 }],
      next: null,
    })),
    consult: vi.fn(async (request) =>
      parseConsultation(consultation(request.selector, request.business_version, overrides), {
        selector: request.selector,
        businessVersion: request.business_version,
      }),
    ),
    ...over,
  }
}

async function open(api: ConsultationApi, knowledgeApi?: KnowledgeApi) {
  document.body.innerHTML = ''
  wrappers.push(
    mount(OperationsAssistantPage, {
      props: knowledgeApi === undefined ? { api } : { api, knowledgeApi },
      attachTo: document.body,
    }),
  )
  await settle()
}
async function pick(selector = SEL_A) {
  q<HTMLButtonElement>(`button[data-selector="${selector}"]`)!.click()
  await settle()
}
async function ask(value: string) {
  const box = q<HTMLTextAreaElement>('#assistant-question')!
  box.value = value
  box.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
  q('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
})

describe('目标与提问', () => {
  it('进入只列出获准目标，选择前不能提问也不自动提问', async () => {
    const api = makeApi()
    await open(api)
    expect(text()).toContain('目录试测登记')
    expect(text()).toContain(SEL_A)
    expect(q('[data-testid=assistant-select-prompt]')).not.toBeNull()
    expect(q('#assistant-question')).toBeNull()
    expect(api.consult).not.toHaveBeenCalled()
    await pick()
    expect(q('[data-testid=assistant-context]')!.textContent).toContain(SEL_A)
    expect(api.consult).not.toHaveBeenCalled()
  })

  it('渲染真实结构：固定解释、稳定引用、时间窗与样本、来源未接入、无预览', async () => {
    await open(makeApi())
    await pick()
    await ask('最近的试测质量如何？')
    expect(q('[data-testid=assistant-explanation]')!.textContent).toContain('已核实的目录试测')
    const item = q('[data-testid=assistant-evidence-item]')!.textContent!
    expect(item).toContain('目录试测（非下游渠道）')
    expect(item).toContain('quality-round:7')
    expect(item).toContain('样本数 24')
    expect(q('[data-testid=assistant-unavailable]')!.textContent).toContain('来源未接入')
    expect(q('[data-testid=assistant-preview]')!.textContent).toContain('未提供')
    expect(q('[data-testid=assistant-preview]')!.textContent).toContain('不是下游渠道')
    expect(q('[data-testid=assistant-turns]')!.textContent).toContain('最近的试测质量如何？')
  })

  it('低覆盖、矛盾、过时分别说明；点击示例问题只提问，没有写入类按钮', async () => {
    const api = makeApi({ assessment: { evidence: [], flags: ['LowCoverage', 'Contradictory', 'Stale'] } })
    await open(api)
    await pick()
    const quick = Array.from(document.querySelectorAll('button')).find((b) => b.textContent?.includes('预览路由复核'))!
    quick.click()
    await settle()
    expect(api.consult).toHaveBeenCalledTimes(1)
    for (const flag of ['LowCoverage', 'Contradictory', 'Stale']) expect(q(`[data-flag=${flag}]`)).not.toBeNull()
    expect(q('[data-testid=assistant-evidence-empty]')).not.toBeNull()
    const labels = Array.from(document.querySelectorAll('button')).map((b) => b.textContent ?? '')
    for (const word of ['审批', '回退', '应用', '执行', '降权']) expect(labels.some((l) => l.includes(word))).toBe(false)
    expect(vi.mocked(api.fetchTargets)).toHaveBeenCalledTimes(1)
  })

  it('Ctrl+Enter 提交；问题不合规时提交按钮不可用', async () => {
    const api = makeApi()
    await open(api)
    await pick()
    const box = q<HTMLTextAreaElement>('#assistant-question')!
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.disabled).toBe(true)
    box.value = '质量'
    box.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.disabled).toBe(false)
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true, cancelable: true }))
    await settle()
    expect(api.consult).toHaveBeenCalledTimes(1)
  })
})

describe('操作历史五态分别呈现', () => {
  const cases: Array<[string, Record<string, unknown>, string]> = [
    ['available', historyAvailable(), '窗口内有记录'],
    ['partial', history({ status: 'partial', window: { start_us: 1, end_us: 2 } }), '仅部分覆盖'],
    ['no_matching_events', history({ status: 'no_matching_events', window: { start_us: 1, end_us: 2 } }), '窗口内无匹配记录'],
    ['not_authorized', history(), '未获准读取'],
    ['unavailable', history({ status: 'unavailable' }), '暂不可用'],
  ]
  for (const [status, value, label] of cases) {
    it(`${status} 显示独立状态文字`, async () => {
      await open(makeApi({ operation_history: value }))
      await pick()
      await ask('操作历史')
      const box = q('[data-testid=assistant-history]')!
      expect(box.getAttribute('data-status')).toBe(status)
      expect(box.textContent).toContain(label)
      expect(box.textContent).toContain('下游业务操作历史尚未接入')
      if (status === 'available') expect(box.textContent).toContain('quality-operation:opaque')
      if (status === 'not_authorized') expect(box.textContent).toContain('不是空历史')
    })
  }
})

describe('失败不把旧答案当作新结果', () => {
  it('第二次失败：只显示失败，旧回合仍标明是之前的问答，显式重新提问才再发', async () => {
    const ok = makeApi()
    const consult = vi.fn().mockImplementationOnce(ok.consult).mockRejectedValueOnce(new ConsultationApiError('unavailable')).mockImplementation(ok.consult)
    const api = makeApi({}, { consult })
    await open(api)
    await pick()
    await ask('第一个问题')
    await ask('第二个问题')
    expect(q('[data-testid=assistant-error]')!.textContent).toContain('这次没有得到答复')
    expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(1)
    expect(q('[data-testid=assistant-turns]')!.textContent).not.toContain('第二个问题')
    await settle()
    expect(consult).toHaveBeenCalledTimes(2)
    Array.from(document.querySelectorAll('button')).find((b) => b.textContent?.trim() === '重新提问')!.click()
    await settle()
    expect(consult).toHaveBeenCalledTimes(3)
    expect(q('[data-testid=assistant-error]')).toBeNull()
    expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(2)
  })

  it('403 清除目标与证据并保留登录提示；409 清旧结果并提示重选', async () => {
    for (const [kind, notice] of [['forbidden', 'assistant-denied'], ['context_changed', 'assistant-reselect']] as const) {
      const consult = vi.fn().mockRejectedValue(new ConsultationApiError(kind))
      const api = makeApi({}, { consult })
      await open(api)
      await pick()
      await ask('质量')
      expect(q(`[data-testid=${notice}]`)).not.toBeNull()
      expect(q('[data-testid=assistant-turns]')).toBeNull()
      expect(q('#assistant-question')).toBeNull()
      expect(text()).not.toContain('已核实的目录试测')
      if (kind === 'forbidden') expect(q('[data-testid=assistant-targets-error]')).not.toBeNull()
      else expect(api.fetchTargets).toHaveBeenCalledTimes(2)
      for (const wrapper of wrappers.splice(0)) wrapper.unmount()
    }
  })

  it('切换目标会清除草稿和上一个目标的回合', async () => {
    await open(makeApi())
    await pick(SEL_A)
    await ask('第一个问题')
    expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(1)
    await pick(SEL_B)
    expect(q('[data-testid=assistant-turns]')).toBeNull()
    expect(q<HTMLTextAreaElement>('#assistant-question')!.value).toBe('')
    expect(q('[data-testid=assistant-context]')!.textContent).toContain(SEL_B)
  })
})

describe('主从布局：目标选择与对话区分开', () => {
  it('左侧只列获准目标；选择目标不会自动提问，右侧先给出空状态', async () => {
    const api = makeApi()
    await open(api)

    const master = q('[data-testid=assistant-master]')!
    expect(master.querySelectorAll('button[data-selector]')).toHaveLength(2)
    expect(q('[data-testid=assistant-target-count]')!.textContent).toContain('已读取 2 个获准目标')

    const detail = q('[data-testid=assistant-detail]')!
    expect(detail.querySelector('[data-testid=assistant-select-prompt]')).not.toBeNull()
    expect(detail.querySelector('#assistant-question')).toBeNull()

    await pick()

    expect(api.consult).not.toHaveBeenCalled()
    expect(detail.querySelector('[data-testid=assistant-empty]')!.textContent).toContain(
      '不会因为选择目标而自动发问',
    )
    expect(detail.querySelector('[data-testid=assistant-turns]')).toBeNull()
  })
})

describe('空列表', () => {
  it('没有获准目标时明确说明，不等同于没有风险', async () => {
    await open(makeApi({}, { fetchTargets: vi.fn(async () => ({ targets: [], next: null })) }))
    expect(q('[data-testid=assistant-targets-empty]')!.textContent).toContain('不代表没有风险')
    void targetsPage
  })
})

describe('知识条目与版本历史（只读）', () => {
  function knowledgeApi(over: Partial<KnowledgeApi> = {}): KnowledgeApi {
    return {
      fetchEntries: vi.fn(async (request) =>
        parseKnowledgeEntries(
          entriesPage([
            { entry: KB_ENTRY_1, head: 2 },
            { entry: KB_ENTRY_2, head: 1 },
          ]),
          request.limit,
        ),
      ),
      fetchHistory: vi.fn(async (request) =>
        parseKnowledgeHistory(historyPage(), {
          after: request.after,
          through: request.through ?? null,
          limit: request.limit,
        }),
      ),
      ...over,
    } as KnowledgeApi
  }

  function clickByText(value: string) {
    const button = Array.from(document.querySelectorAll('button')).find((item) => item.textContent?.includes(value))
    button!.click()
  }
  async function openKnowledge() {
    clickByText('打开知识区')
    await settle()
  }
  async function pickKnowledgeEntry(entry = KB_ENTRY_1) {
    q<HTMLButtonElement>(`button[data-entry="${entry}"]`)!.click()
    await settle()
  }

  it('未显式打开不读取条目；选择目标后才出现打开入口', async () => {
    const kb = knowledgeApi()
    await open(makeApi(), kb)
    expect(q('[data-testid=assistant-knowledge-prompt]')).not.toBeNull()
    expect(q('[data-testid=assistant-knowledge-open]')).toBeNull()
    expect(kb.fetchEntries).not.toHaveBeenCalled()
    await pick()
    expect(q('[data-testid=assistant-knowledge-open]')).not.toBeNull()
    expect(kb.fetchEntries).not.toHaveBeenCalled()
    expect(kb.fetchHistory).not.toHaveBeenCalled()
  })

  it('打开后列条目；点击条目才读历史并渲染版本、时间与三种头', async () => {
    const kb = knowledgeApi()
    await open(makeApi(), kb)
    await pick()
    await openKnowledge()
    expect(kb.fetchEntries).toHaveBeenCalledTimes(1)
    expect(kb.fetchHistory).not.toHaveBeenCalled()
    expect(document.querySelectorAll('[data-testid=assistant-knowledge-entry]')).toHaveLength(2)
    await pickKnowledgeEntry()
    expect(kb.fetchHistory).toHaveBeenCalledTimes(1)
    const headers = q('[data-testid=assistant-knowledge-headers]')!.textContent!
    expect(headers).toContain('列表头')
    expect(headers).toContain('当前头')
    expect(headers).toContain('浏览边界')
    expect(document.querySelectorAll('[data-testid=assistant-knowledge-revision]')).toHaveLength(2)
    expect(q('[data-testid=assistant-knowledge-revision]')!.textContent).toContain('已复核')
    expect(text()).toContain('目录试测（非下游渠道）')
    expect(text()).toContain('样本 24')
  })

  it('details:null 只显示详情不可查看，不推断状态或证据', async () => {
    const kb = knowledgeApi({
      fetchHistory: vi.fn(async (request) =>
        parseKnowledgeHistory(historyPage({ revisions: [revision({ number: 1, details: null })] }), {
          after: request.after,
          through: request.through ?? null,
          limit: request.limit,
        }),
      ),
    })
    await open(makeApi(), kb)
    await pick()
    await openKnowledge()
    await pickKnowledgeEntry()
    expect(q('[data-testid=assistant-knowledge-details-null]')!.textContent).toContain('该版本详情不可查看')
    expect(q('[data-testid=assistant-knowledge-evidence]')).toBeNull()
    expect(q('[data-testid=assistant-knowledge-rollback]')).toBeNull()
  })

  it('展示状态、来源、样本、低样本/矛盾标识与回退形成关联', async () => {
    const kb = knowledgeApi({
      fetchHistory: vi.fn(async (request) =>
        parseKnowledgeHistory(
          historyPage({
            revisions: [
              revision({
                number: 2,
                details: details({
                  change: { lesson: 'ReviewQuality', status: 'NeedsCheck', reason: 'Rollback' },
                  rollback_of: 1,
                  evidence: assessment({ flags: ['LowCoverage', 'Contradictory'], evidence: [evidence({ coverage: 3 })] }),
                }),
              }),
            ],
          }),
          { after: request.after, through: request.through ?? null, limit: request.limit },
        ),
      ),
    })
    await open(makeApi(), kb)
    await pick()
    await openKnowledge()
    await pickKnowledgeEntry()
    const revisionBox = q('[data-testid=assistant-knowledge-revision]')!
    expect(revisionBox.getAttribute('data-status')).toBe('NeedsCheck')
    expect(revisionBox.textContent).toContain('待核对')
    expect(revisionBox.textContent).toContain('目录试测（非下游渠道）')
    expect(revisionBox.textContent).toContain('样本 3')
    expect(q('[data-flag=LowCoverage]')).not.toBeNull()
    expect(q('[data-flag=Contradictory]')).not.toBeNull()
    expect(q('[data-testid=assistant-knowledge-rollback]')!.textContent).toContain('源版本 v1')
  })

  it('409 提示刷新或重选，且不复用无效页', async () => {
    const kb = knowledgeApi({ fetchHistory: vi.fn().mockRejectedValue(new KnowledgeApiError('context_changed')) })
    await open(makeApi(), kb)
    await pick()
    await openKnowledge()
    await pickKnowledgeEntry()
    expect(q('[data-testid=assistant-knowledge-reselect]')).not.toBeNull()
    expect(document.querySelectorAll('[data-testid=assistant-knowledge-revision]')).toHaveLength(0)
    expect(text()).toContain('刷新条目')
  })

  it('503 提供人工重试，不自动重发', async () => {
    const fetchHistory = vi
      .fn()
      .mockRejectedValueOnce(new KnowledgeApiError('unavailable', undefined, 'knowledge_not_configured'))
      .mockImplementationOnce(async (request: Parameters<KnowledgeApi['fetchHistory']>[0]) =>
        parseKnowledgeHistory(historyPage(), {
          after: request.after,
          through: request.through ?? null,
          limit: request.limit,
        }),
      )
    const kb = knowledgeApi({ fetchHistory })
    await open(makeApi(), kb)
    await pick()
    await openKnowledge()
    await pickKnowledgeEntry()
    const error = q('[data-testid=assistant-knowledge-history-error]')!
    expect(error.textContent).toContain('尚未装配')
    await settle()
    expect(fetchHistory).toHaveBeenCalledTimes(1)
    const retry = Array.from(error.querySelectorAll('button')).find((item) => item.textContent?.includes('重试'))
    retry!.click()
    await settle()
    expect(fetchHistory).toHaveBeenCalledTimes(2)
    expect(document.querySelectorAll('[data-testid=assistant-knowledge-revision]')).toHaveLength(2)
  })

  it('403 清除该范围知识状态并保留登录；没有写类按钮', async () => {
    const kb = knowledgeApi({ fetchEntries: vi.fn().mockRejectedValue(new KnowledgeApiError('forbidden')) })
    await open(makeApi(), kb)
    await pick()
    await openKnowledge()
    expect(q('[data-testid=assistant-knowledge-error]')!.textContent).toContain('登录会话没有结束')
    expect(q('[data-testid=assistant-knowledge-entry]')).toBeNull()
    const labels = Array.from(document.querySelectorAll('button')).map((item) => item.textContent ?? '')
    for (const word of ['审批', '回退', '应用', '执行', '降权']) expect(labels.some((label) => label.includes(word))).toBe(false)
  })

  it('切换目标会清除知识条目与历史', async () => {
    const kb = knowledgeApi()
    await open(makeApi(), kb)
    await pick(SEL_A)
    await openKnowledge()
    await pickKnowledgeEntry()
    expect(q('[data-testid=assistant-knowledge-history]')).not.toBeNull()
    await pick(SEL_B)
    expect(q('[data-testid=assistant-knowledge-history]')).toBeNull()
    expect(q('[data-testid=assistant-knowledge-entry]')).toBeNull()
    expect(kb.fetchEntries).toHaveBeenCalledTimes(1)
  })
})
