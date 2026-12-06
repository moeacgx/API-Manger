import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ConsultationApi } from '@/api/consultation'
import { parseConsultation } from '@/api/consultation-contract'
import { SEL_A, SEL_B, consultation } from '@/api/consultation-fixtures'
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
import AssistantKnowledgeView from './AssistantKnowledgeView.vue'

// 知识库视图（只读）：先选获准目标，再显式打开条目；点条目才读历史。随运营助手右侧抽屉按需挂载。
// 接口全部由桩给出；不启动浏览器或真实后端。

let wrappers: VueWrapper[] = []
const settle = async () => {
  for (let i = 0; i < 6; i++) await flushPromises()
}
const text = () => document.body.textContent ?? ''
const q = <T extends Element>(selector: string) => document.querySelector<T>(selector)

function makeApi(): ConsultationApi {
  return {
    fetchTargets: vi.fn(async () => ({
      targets: [{ selector: SEL_A, businessVersion: 4 }, { selector: SEL_B, businessVersion: 4 }],
      next: null,
    })),
    consult: vi.fn(async (request) =>
      parseConsultation(consultation(request.selector, request.business_version), {
        selector: request.selector,
        businessVersion: request.business_version,
      }),
    ),
  }
}

async function open(api: ConsultationApi, knowledgeApi?: KnowledgeApi) {
  document.body.innerHTML = ''
  wrappers.push(
    mount(AssistantKnowledgeView, {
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

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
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
    expect(q('[data-testid=assistant-knowledge-view-prompt]')).not.toBeNull()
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
