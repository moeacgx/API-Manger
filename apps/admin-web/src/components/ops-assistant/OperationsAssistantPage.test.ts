import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ConsultationApi } from '@/api/consultation'
import { ConsultationApiError, parseConsultation } from '@/api/consultation-contract'
import { SEL_A, SEL_B, consultation, history, historyAvailable } from '@/api/consultation-fixtures'
import OperationsAssistantPage from './OperationsAssistantPage.vue'

// 页面级（聊天）：进入只有可用的输入框；目标收在目标图标里，选择不自动发问；无目标发送只引导选择并保留草稿；
// 记录从旧到新，结论在前、证据按需展开；中文输入法组合与 Shift+Enter 不误发；失败不把旧答案当作新结果。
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
async function openPicker() {
  q<HTMLButtonElement>('[data-testid=assistant-target-button]')!.click()
  await settle()
}
async function pick(selector = SEL_A) {
  if (q('[data-testid=assistant-target-dialog]') === null) await openPicker()
  q<HTMLButtonElement>(`button[data-selector="${selector}"]`)!.click()
  await settle()
}
async function type(value: string) {
  const box = q<HTMLTextAreaElement>('#assistant-question')!
  box.value = value
  box.dispatchEvent(new Event('input', { bubbles: true }))
  await flushPromises()
}
async function send() {
  q('[data-testid=assistant-composer]')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}
async function ask(value: string) {
  await type(value)
  await send()
}
const draft = () => q<HTMLTextAreaElement>('#assistant-question')!.value

afterEach(() => {
  for (const wrapper of wrappers) wrapper.unmount()
  wrappers = []
  document.body.innerHTML = ''
})

describe('进入即聊天：输入与快捷提问', () => {
  it('快捷提问填入草稿，保留目标选择和显式发送', async () => {
    const api = makeApi()
    await open(api)
    expect(q('[data-testid=assistant-empty]')!.textContent).toContain('开始与运营助手对话')
    expect(q('#assistant-question')).not.toBeNull()
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.getAttribute('aria-label')).toBe('发送')
    expect(q('button[data-selector]')).toBeNull()
    expect(q('[data-testid=assistant-target-dialog]')).toBeNull()
    expect(q('[data-testid=assistant-context]')).toBeNull()
    expect(q('h1')).toBeNull()
    expect(q('[data-testid=agent-action-panel]')).toBeNull()
    const shortcut = q<HTMLButtonElement>('[aria-label="快捷提问"] button')!
    expect(shortcut.textContent).toContain('试测质量')
    shortcut.click()
    await flushPromises()
    expect(q<HTMLTextAreaElement>('#assistant-question')!.value).toContain('试测')
    expect(api.fetchTargets).toHaveBeenCalledTimes(1)
    expect(api.consult).not.toHaveBeenCalled()
  })

  it('目标弹窗有可访问的关闭按钮，关闭不选择也不发问', async () => {
    const api = makeApi()
    await open(api)
    await openPicker()
    const close = q<HTMLButtonElement>('[data-testid=assistant-target-dialog] button[aria-label=关闭]')!
    expect(close.getAttribute('title')).toBe('关闭')
    close.click()
    await settle()
    expect(q('[data-testid=assistant-target-dialog]')).toBeNull()
    expect(q('[data-testid=assistant-target-button]')!.getAttribute('aria-label')).toBe('选择目标')
    expect(api.consult).not.toHaveBeenCalled()
  })

  it('目标图标才呈现已有选择器；选择目标不自动发问', async () => {
    const api = makeApi()
    await open(api)
    await openPicker()
    expect(q('[data-testid=assistant-master]')!.querySelectorAll('button[data-selector]')).toHaveLength(2)
    expect(text()).toContain('目录试测登记')
    expect(q('[data-testid=assistant-target-count]')!.textContent).toContain('已读取 2 个获准目标')
    await pick()
    expect(q('[data-testid=assistant-target-dialog]')).toBeNull()
    // 选中状态只体现在目标图标上；UUID 与业务版本留在点开的选择器里，输入框下不常驻。
    expect(q('[data-testid=assistant-context]')).toBeNull()
    expect(q('[data-testid=assistant-target-button]')!.getAttribute('aria-label')).toBe('更换目标')
    expect(q('[data-testid=assistant-composer]')!.textContent).not.toContain(SEL_A)
    await openPicker()
    const chosen = q(`button[data-selector="${SEL_A}"]`)!
    expect(chosen.getAttribute('aria-pressed')).toBe('true')
    expect(chosen.textContent).toContain('业务版本 4')
    expect(api.consult).not.toHaveBeenCalled()
    expect(q('[data-testid=assistant-turns]')).toBeNull()
  })
})

describe('无目标时发送：引导选择并保留初始草稿', () => {
  it('多个目标：打开选择器，草稿保留；选目标不发问，再次发送才提问', async () => {
    const api = makeApi()
    await open(api)
    await type('最近的试测质量如何？')
    await send()
    expect(api.consult).not.toHaveBeenCalled()
    expect(q('[data-testid=assistant-target-dialog]')).not.toBeNull()
    expect(q('[data-testid=assistant-need-target]')).not.toBeNull()
    expect(draft()).toBe('最近的试测质量如何？')
    await pick(SEL_B)
    expect(api.consult).not.toHaveBeenCalled()
    expect(draft()).toBe('最近的试测质量如何？')
    expect(q('[data-testid=assistant-need-target]')).toBeNull()
    await send()
    expect(api.consult).toHaveBeenCalledTimes(1)
    expect(vi.mocked(api.consult).mock.calls[0]![0]).toEqual({ selector: SEL_B, question: '最近的试测质量如何？', business_version: 4 })
    expect(draft()).toBe('')
  })

  it('只有一个获准目标且没有续页：仅在明确发送时使用这个精确目标', async () => {
    const api = makeApi({}, { fetchTargets: vi.fn(async () => ({ targets: [{ selector: SEL_A, businessVersion: 4 }], next: null })) })
    await open(api)
    expect(api.consult).not.toHaveBeenCalled()
    expect(q('[data-testid=assistant-context]')).toBeNull()
    await ask('质量')
    expect(api.consult).toHaveBeenCalledTimes(1)
    expect(vi.mocked(api.consult).mock.calls[0]![0]).toEqual({ selector: SEL_A, question: '质量', business_version: 4 })
    expect(q('[data-testid=assistant-target-dialog]')).toBeNull()
    expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(1)
  })

  it('只有一个目标但仍有续页：不能代选，引导选择', async () => {
    const api = makeApi({}, { fetchTargets: vi.fn(async () => ({ targets: [{ selector: SEL_A, businessVersion: 4 }], next: 'cursor-1' })) })
    await open(api)
    await ask('质量')
    expect(api.consult).not.toHaveBeenCalled()
    expect(q('[data-testid=assistant-target-dialog]')).not.toBeNull()
    expect(draft()).toBe('质量')
  })

  it('目标列表未加载完时发送：引导选择，不发问', async () => {
    const api = makeApi({}, { fetchTargets: vi.fn(() => new Promise<never>(() => {})) })
    await open(api)
    await ask('质量')
    expect(api.consult).not.toHaveBeenCalled()
    expect(q('[data-testid=assistant-target-dialog]')).not.toBeNull()
    expect(draft()).toBe('质量')
  })

  it('目标列表读取失败时发送：引导选择并在选择器里给出重试，不发问', async () => {
    const api = makeApi({}, { fetchTargets: vi.fn().mockRejectedValue(new ConsultationApiError('unavailable')) })
    await open(api)
    await ask('质量')
    expect(api.consult).not.toHaveBeenCalled()
    expect(q('[data-testid=assistant-targets-error]')).not.toBeNull()
    expect(draft()).toBe('质量')
  })

  it('没有获准目标时明确说明，不等同于没有风险，草稿保留', async () => {
    await open(makeApi({}, { fetchTargets: vi.fn(async () => ({ targets: [], next: null })) }))
    await ask('质量')
    expect(q('[data-testid=assistant-targets-empty]')!.textContent).toContain('不代表没有风险')
    expect(draft()).toBe('质量')
  })
})

describe('输入与提交', () => {
  it('Enter 提交，Ctrl+Enter 也提交；Shift+Enter 换行不提交', async () => {
    const api = makeApi()
    await open(api)
    await pick()
    await type('质量')
    const box = q<HTMLTextAreaElement>('#assistant-question')!
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true, bubbles: true, cancelable: true }))
    await settle()
    expect(api.consult).not.toHaveBeenCalled()
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
    await settle()
    expect(api.consult).toHaveBeenCalledTimes(1)
    await type('再问')
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true, cancelable: true }))
    await settle()
    expect(api.consult).toHaveBeenCalledTimes(2)
  })

  it('Shift+Enter 的换行可以继续发送：只在提问副本折成空格，草稿与显示保持原文；其他控制字符仍拒绝', async () => {
    const api = makeApi()
    await open(api)
    await pick()
    await type('第一行\n第二行')
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.disabled).toBe(false)
    expect(draft()).toBe('第一行\n第二行')
    q<HTMLTextAreaElement>('#assistant-question')!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
    )
    await settle()
    expect(api.consult).toHaveBeenCalledTimes(1)
    expect(vi.mocked(api.consult).mock.calls[0]![0]).toEqual({ selector: SEL_A, question: '第一行 第二行', business_version: 4 })
    expect(q('[data-testid=assistant-question-bubble]')!.textContent).toContain('第一行\n第二行')
    expect(draft()).toBe('')

    await type('\r\n\r\n')
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.disabled).toBe(true)
    await type('含控制字符\u0007')
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.disabled).toBe(true)
    await type('含制表\t符')
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.disabled).toBe(true)
    expect(api.consult).toHaveBeenCalledTimes(1)
  })

  it('输入法组合期间的 Enter 只确认候选字，不误发', async () => {
    const api = makeApi()
    await open(api)
    await pick()
    await type('质量')
    const box = q<HTMLTextAreaElement>('#assistant-question')!
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true, cancelable: true }))
    const legacy = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    Object.defineProperty(legacy, 'keyCode', { value: 229 })
    box.dispatchEvent(legacy)
    await settle()
    expect(api.consult).not.toHaveBeenCalled()
    expect(draft()).toBe('质量')
  })

  it('发送键可用且有名称；空问题不可发送', async () => {
    const api = makeApi()
    await open(api)
    await pick()
    const button = q<HTMLButtonElement>('[data-testid=assistant-submit]')!
    expect(button.disabled).toBe(true)
    await type('质量')
    expect(button.disabled).toBe(false)
    button.click()
    await settle()
    expect(api.consult).toHaveBeenCalledTimes(1)
  })

  it('不合规的问题只给简短提示，不发送', async () => {
    const api = makeApi()
    await open(api)
    await pick()
    await type('x'.repeat(2000))
    expect(q<HTMLButtonElement>('[data-testid=assistant-submit]')!.disabled).toBe(true)
    expect(q('#assistant-question-hint')!.textContent).toContain('问题需非空')
  })

  it('等待回答时新写的草稿不会被清掉', async () => {
    type Result = ReturnType<typeof parseConsultation>
    let release: (value: Result) => void = () => {}
    const consult = vi.fn(
      () =>
        new Promise<Result>((resolve) => {
          release = resolve
        }),
    )
    await open(makeApi({}, { consult }))
    await pick()
    await ask('第一个')
    expect(q('[data-testid=assistant-asking]')).not.toBeNull()
    expect(q('[data-testid=assistant-pending]')!.textContent).toContain('第一个')
    await type('第二个草稿')
    release(parseConsultation(consultation(SEL_A, 4), { selector: SEL_A, businessVersion: 4 }))
    await settle()
    expect(draft()).toBe('第二个草稿')
    expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(1)
  })
})

describe('回答：结论在前，证据与记录按需展开', () => {
  it('渲染真实结构：固定解释先显示；证据与记录在默认收起的区域，展开后有稳定引用、时间窗与样本', async () => {
    await open(makeApi())
    await pick()
    await ask('最近的试测质量如何？')
    expect(q('[data-testid=assistant-explanation]')!.textContent).toContain('已核实的目录试测')
    expect(q<HTMLDetailsElement>('[data-testid=assistant-details]')!.open).toBe(false)
    const item = q('[data-testid=assistant-evidence-item]')!.textContent!
    expect(item).toContain('目录试测（非下游渠道）')
    expect(item).toContain('quality-round:7')
    expect(item).toContain('样本数 24')
    expect(q('[data-testid=assistant-unavailable]')!.textContent).toContain('来源未接入')
    expect(q('[data-testid=assistant-preview]')!.textContent).toContain('未提供')
    expect(q('[data-testid=assistant-preview]')!.textContent).toContain('不是下游渠道')
    expect(q('[data-testid=assistant-turns]')!.textContent).toContain('最近的试测质量如何？')
  })

  it('普通状态、意图与外部提供者说明收进「查看证据与记录」；待人工复核与低样本类标识留在正文旁', async () => {
    await open(makeApi({ provider_failure: 'deadline' }))
    await pick()
    await ask('质量')
    const details = q<HTMLDetailsElement>('[data-testid=assistant-details]')!
    expect(details.querySelector('summary')!.textContent).toBe('查看证据与记录')
    expect(details.textContent).toContain('已解释')
    expect(details.querySelector('[data-testid=assistant-provider]')).not.toBeNull()
    const outside = q('[data-testid=assistant-turn]')!.cloneNode(true) as HTMLElement
    outside.querySelector('[data-testid=assistant-details]')!.remove()
    expect(outside.textContent).toContain('已核实的目录试测')
    expect(outside.textContent).not.toContain('已解释')
    expect(outside.querySelector('[data-testid=assistant-provider]')).toBeNull()

    for (const wrapper of wrappers.splice(0)) wrapper.unmount()
    await open(makeApi({ status: 'manual_review', assessment: { evidence: [], flags: ['LowCoverage'] } }))
    await pick()
    await ask('质量')
    const visible = q('[data-testid=assistant-turn]')!.cloneNode(true) as HTMLElement
    visible.querySelector('[data-testid=assistant-details]')!.remove()
    expect(visible.textContent).toContain('待人工复核')
    expect(visible.textContent).toContain('低覆盖')
  })

  it('低覆盖、矛盾、过时在回答旁直接标出并在证据里分别说明；没有写入类按钮', async () => {
    const api = makeApi({ assessment: { evidence: [], flags: ['LowCoverage', 'Contradictory', 'Stale'] } })
    await open(api)
    await pick()
    await ask('我能预览路由复核建议吗？')
    expect(api.consult).toHaveBeenCalledTimes(1)
    for (const flag of ['LowCoverage', 'Contradictory', 'Stale']) expect(q(`[data-flag=${flag}]`)).not.toBeNull()
    expect(q('[data-testid=assistant-evidence-empty]')).not.toBeNull()
    const labels = Array.from(document.querySelectorAll('button')).map((b) => `${b.textContent ?? ''}${b.getAttribute('aria-label') ?? ''}`)
    for (const word of ['审批', '回退', '应用', '执行', '降权']) expect(labels.some((l) => l.includes(word))).toBe(false)
    expect(vi.mocked(api.fetchTargets)).toHaveBeenCalledTimes(1)
  })

  it('记录从旧到新；最新一条滚到可见，输入框始终粘底可见', async () => {
    const scrollIntoView = vi.fn()
    Object.defineProperty(Element.prototype, 'scrollIntoView', { configurable: true, value: scrollIntoView })
    try {
      await open(makeApi())
      await pick()
      await ask('第一个问题')
      await ask('第二个问题')
      await ask('第三个问题')
      const turns = Array.from(document.querySelectorAll('[data-testid=assistant-turn]'))
      expect(turns.map((turn) => turn.querySelector('[data-testid=assistant-question-bubble]')!.textContent!.trim())).toEqual([
        '第一个问题',
        '第二个问题',
        '第三个问题',
      ])
      expect(turns.at(-1)!.hasAttribute('data-tail')).toBe(true)
      expect(turns.slice(0, -1).some((turn) => turn.hasAttribute('data-tail'))).toBe(false)
      expect(scrollIntoView).toHaveBeenCalled()
      expect(q('[data-testid=assistant-composer]')!.className).toContain('sticky')
      expect(q('#assistant-question')).not.toBeNull()
    } finally {
      Reflect.deleteProperty(Element.prototype, 'scrollIntoView')
    }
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
  it('第二次失败：只显示失败，旧回合仍保留，显式重新提问才再发', async () => {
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

  it('403 清除目标与证据并保留登录提示；409 清旧结果并提示重选；之后不自动重试', async () => {
    for (const [kind, notice] of [['forbidden', 'assistant-denied'], ['context_changed', 'assistant-reselect']] as const) {
      const consult = vi.fn().mockRejectedValue(new ConsultationApiError(kind))
      const api = makeApi({}, { consult })
      await open(api)
      await pick()
      await ask('质量')
      expect(q(`[data-testid=${notice}]`)).not.toBeNull()
      expect(q('[data-testid=assistant-turns]')).toBeNull()
      expect(q('[data-testid=assistant-context]')).toBeNull()
      expect(text()).not.toContain('已核实的目录试测')
      if (kind === 'forbidden') {
        await openPicker()
        expect(q('[data-testid=assistant-targets-error]')).not.toBeNull()
      } else {
        expect(api.fetchTargets).toHaveBeenCalledTimes(2)
      }
      expect(consult).toHaveBeenCalledTimes(1)
      for (const wrapper of wrappers.splice(0)) wrapper.unmount()
    }
  })

  it('403/409 后重新读取只剩一项：发送只打开选择器；显式选择不提问；再次发送才提问', async () => {
    for (const kind of ['forbidden', 'context_changed'] as const) {
      const ok = makeApi()
      const consult = vi.fn().mockRejectedValueOnce(new ConsultationApiError(kind)).mockImplementation(ok.consult)
      const two = [{ selector: SEL_A, businessVersion: 4 }, { selector: SEL_B, businessVersion: 4 }]
      const fetchTargets = vi
        .fn()
        .mockImplementationOnce(async () => ({ targets: two, next: null }))
        .mockImplementation(async () => ({ targets: [{ selector: SEL_A, businessVersion: 4 }], next: null }))
      await open(makeApi({}, { consult, fetchTargets }))
      await pick(SEL_A)
      await ask('质量')
      expect(consult).toHaveBeenCalledTimes(1)
      expect(q(`[data-testid=${kind === 'forbidden' ? 'assistant-denied' : 'assistant-reselect'}]`)).not.toBeNull()
      if (kind === 'forbidden') {
        // 403 后用户手动重新读取目标；409 已经自动重读（只读）。
        await openPicker()
        Array.from(document.querySelectorAll('button')).find((b) => b.textContent?.includes('重新读取目标'))!.click()
        await settle()
        q<HTMLButtonElement>('[data-testid=assistant-target-dialog] button[aria-label=关闭]')!.click()
        await settle()
      }
      expect(fetchTargets).toHaveBeenCalledTimes(2)

      // 只剩一个选项、无续页，也不能代选：发送只打开选择器并保留草稿。
      await ask('第二次输入')
      expect(consult).toHaveBeenCalledTimes(1)
      expect(q('[data-testid=assistant-target-dialog]')).not.toBeNull()
      expect(q('[data-testid=assistant-need-target]')).not.toBeNull()
      expect(draft()).toBe('第二次输入')

      // 显式选择只是选择：不提问，草稿保留；再次发送才提问，请求带这个精确目标。
      await pick(SEL_A)
      expect(consult).toHaveBeenCalledTimes(1)
      expect(draft()).toBe('第二次输入')
      expect(q('[data-testid=assistant-reselect]')).toBeNull()
      expect(q('[data-testid=assistant-denied]')).toBeNull()
      await send()
      expect(consult).toHaveBeenCalledTimes(2)
      expect(consult.mock.calls[1]![0]).toEqual({ selector: SEL_A, question: '第二次输入', business_version: 4 })
      for (const wrapper of wrappers.splice(0)) wrapper.unmount()
    }
  })

  it('409 后没有目标：再次发送只引导重新选择，不自动降级或重试', async () => {
    const consult = vi.fn().mockRejectedValue(new ConsultationApiError('context_changed'))
    const api = makeApi({}, { consult })
    await open(api)
    await pick()
    await ask('质量')
    expect(consult).toHaveBeenCalledTimes(1)
    await ask('质量')
    expect(consult).toHaveBeenCalledTimes(1)
    expect(q('[data-testid=assistant-target-dialog]')).not.toBeNull()
    expect(draft()).toBe('质量')
  })

  it('切换目标会清除草稿和上一个目标的回合', async () => {
    await open(makeApi())
    await pick(SEL_A)
    await ask('第一个问题')
    expect(document.querySelectorAll('[data-testid=assistant-turn]')).toHaveLength(1)
    await type('旧目标的草稿')
    await pick(SEL_B)
    expect(q('[data-testid=assistant-turns]')).toBeNull()
    expect(draft()).toBe('')
    expect(q('[data-testid=assistant-target-button]')!.getAttribute('aria-label')).toBe('更换目标')
    await openPicker()
    expect(q(`button[data-selector="${SEL_B}"]`)!.getAttribute('aria-pressed')).toBe('true')
    expect(q(`button[data-selector="${SEL_A}"]`)!.getAttribute('aria-pressed')).toBe('false')
  })
})
