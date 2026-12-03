import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ConsultationApi } from '@/api/consultation'
import { ConsultationApiError, parseConsultation } from '@/api/consultation-contract'
import { SEL_A, SEL_B, consultation, history, historyAvailable, targetsPage } from '@/api/consultation-fixtures'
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

async function open(api: ConsultationApi) {
  document.body.innerHTML = ''
  wrappers.push(mount(OperationsAssistantPage, { props: { api }, attachTo: document.body }))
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

describe('空列表', () => {
  it('没有获准目标时明确说明，不等同于没有风险', async () => {
    await open(makeApi({}, { fetchTargets: vi.fn(async () => ({ targets: [], next: null })) }))
    expect(q('[data-testid=assistant-targets-empty]')!.textContent).toContain('不代表没有风险')
    void targetsPage
  })
})
