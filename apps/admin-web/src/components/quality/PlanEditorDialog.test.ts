import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { fetchLines, LineItem } from '@/api/catalog'
import type { PlanDetail, PlanSpec } from '@/api/quality'
import type { SaveConflict } from '@/composables/useQuality'
import PlanEditorDialog from '@/components/quality/PlanEditorDialog.vue'

// 正式方案分步向导：
// - 主线逐个问题前进，只有复核页显式保存；回车不会提前提交。
// - 前进、返回、进入执行参数/预算都不会丢掉草稿。
// - 编辑旧版本走同一向导，未改的字段保持原值；409 仍按显式读取后的版本重提。
// - 构建失败指出具体字段，并给回对应步骤的入口。

let wrapper: VueWrapper | null = null

afterEach(() => {
  wrapper?.unmount()
  wrapper = null
  document.body.innerHTML = ''
})

function line(overrides: Partial<LineItem> = {}): LineItem {
  return {
    id: 'line-1',
    model_key: 'gpt-x',
    model_name: 'GPT X',
    listed: true,
    quote: {
      state: 'unverified',
      nominal_multiplier: null,
      effective_multiplier: null,
      currency: null,
      billing_unit: null,
      checked_at: null,
    },
    site_id: 'site-1',
    site_name: '站点一',
    group_id: 'group-1',
    group_name: '分组一',
    category_key: '',
    confirmed_tag_keys: [],
    ...overrides,
  }
}

function searchStub(items: LineItem[] = [line()]): typeof fetchLines {
  return (async () => ({
    items,
    total: items.length,
    page: 1,
    limit: 6,
  })) as unknown as typeof fetchLines
}

function editSpec(): PlanSpec {
  return {
    name: '旧方案',
    enabled: true,
    selections: [
      {
        line_id: 'l1',
        group_id: 'g1',
        checks: [
          { kind: 'availability', required: true, samples: 1, minimum_samples: 1 },
          { kind: 'candy', required: false, samples: 4, minimum_samples: 2 },
          { kind: 'cache_stability', required: true, samples: 3, minimum_samples: 3 },
        ],
      },
      {
        line_id: 'l2',
        group_id: 'g2',
        checks: [{ kind: 'availability', required: true, samples: 1, minimum_samples: 1 }],
      },
    ],
    rounds: 7,
    interval_seconds: 120,
    minimum_observation_seconds: 300,
    sample_observation_ms: 800,
    periodic_seconds: 3600,
    maximum_concurrency: 4,
    round_requests: 16,
    round_timeout_seconds: 20,
    request_timeout_seconds: 5,
    line_budget: { requests: 40, tokens: 200000, cost_micros_cny: 500000 },
    plan_budget: { requests: 400, tokens: 4000000, cost_micros_cny: 6000000 },
    cache_policy: null,
  }
}

function editDetail(version = 5): PlanDetail {
  return {
    key: 'p1',
    version,
    spec: editSpec(),
    reserved: { requests: 4, tokens: 8192, cost_micros_cny: 40 },
  }
}

async function settle() {
  await flushPromises()
  await flushPromises()
}

async function mountDialog(overrides: Record<string, unknown> = {}) {
  wrapper = mount(PlanEditorDialog, {
    props: {
      open: true,
      mode: 'create',
      plan: null,
      conflict: null,
      saving: false,
      search: searchStub(),
      ...overrides,
    },
    attachTo: document.body,
  })
  await settle()
  return wrapper
}

function dialog(): HTMLElement {
  const element = document.querySelector('[data-slot="dialog-content"]')
  expect(element, '方案向导对话框').toBeTruthy()
  return element as HTMLElement
}

function dialogText(): string {
  return (dialog().textContent ?? '').replace(/\s+/g, ' ')
}

function buttonByText(text: string): HTMLButtonElement | undefined {
  return Array.from(dialog().querySelectorAll('button')).find(
    (button) => (button.textContent ?? '').trim() === text,
  )
}

async function clickText(text: string) {
  const button = buttonByText(text)
  expect(button, `按钮「${text}」`).toBeTruthy()
  button!.click()
  await settle()
}

async function next() {
  await clickText('下一步')
}

async function setInput(id: string, value: string) {
  const element = document.getElementById(id) as HTMLInputElement | null
  expect(element, `输入框 ${id}`).toBeTruthy()
  element!.value = value
  element!.dispatchEvent(new Event('input'))
  await settle()
}

async function toggle(id: string) {
  const element = document.getElementById(id) as HTMLElement | null
  expect(element, `开关 ${id}`).toBeTruthy()
  element!.click()
  await settle()
}

async function submitWizard() {
  const form = dialog().querySelector('[data-testid="plan-wizard-form"]') as HTMLFormElement
  form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
  await settle()
}

async function addFirstLine() {
  await setInput('quality-line-query', 'GPT')
  await clickText('搜索')
  await clickText('加入方案')
}

function checkRoot(kind: string): HTMLElement {
  const element = dialog().querySelector(`[data-check-kind="${kind}"]`)
  expect(element, `测项 ${kind}`).toBeTruthy()
  return element as HTMLElement
}

async function setCheckMode(kind: string, mode: 'off' | 'optional' | 'required') {
  const input = checkRoot(kind).querySelector(`input[value="${mode}"]`) as HTMLInputElement
  expect(input, `测项 ${kind} 的 ${mode}`).toBeTruthy()
  input.click()
  await settle()
}

async function openCheckSamples(kind: string) {
  const button = checkRoot(kind).querySelector(
    `[data-testid="check-samples-${kind}"]`,
  ) as HTMLButtonElement | null
  expect(button, `展开 ${kind} 样本数`).toBeTruthy()
  button!.click()
  await settle()
}

async function setCheckSamples(kind: string, samples: string, minimum: string) {
  const inputs = checkRoot(kind).querySelectorAll('input[inputmode="numeric"]')
  expect(inputs, `${kind} 的样本输入`).toHaveLength(2)
  ;(inputs[0] as HTMLInputElement).value = samples
  inputs[0]!.dispatchEvent(new Event('input'))
  ;(inputs[1] as HTMLInputElement).value = minimum
  inputs[1]!.dispatchEvent(new Event('input'))
  await settle()
}

function submittedPayload(): { key: string; expectedVersion: number; spec: PlanSpec } {
  const events = wrapper!.emitted('submit')
  expect(events, '还没有提交').toBeTruthy()
  expect(events).toHaveLength(1)
  return events![0]![0] as { key: string; expectedVersion: number; spec: PlanSpec }
}

describe('正式方案向导：新建', () => {
  it('回车只前进不保存；测项可先选可选再展开样本；只有复核页提交一次', async () => {
    const mounted = await mountDialog()

    await setInput('quality-plan-name', '草稿方案')
    await submitWizard()
    expect(mounted.emitted('submit')).toBeUndefined()
    expect(document.getElementById('quality-plan-key')).not.toBeNull()

    await setInput('quality-plan-key', 'test_plan')
    await next()
    expect(document.getElementById('quality-line-query')).not.toBeNull()

    // 目录检索是向导内部的小表单；回车只触发检索，不会把步骤推走。
    const innerForm = document
      .getElementById('quality-line-query')!
      .closest('form') as HTMLFormElement
    innerForm.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await settle()
    expect(document.getElementById('quality-line-query')).not.toBeNull()

    await addFirstLine()
    await next()

    await setCheckMode('candy', 'optional')
    await openCheckSamples('candy')
    await setCheckSamples('candy', '5', '2')
    expect(dialogText()).toContain('样本 5 / 最少 2')

    await next()
    expect(document.getElementById('quality-plan-enabled')).not.toBeNull()
    await toggle('quality-plan-enabled')
    expect(document.getElementById('quality-plan-enabled')!.getAttribute('data-state')).toBe(
      'checked',
    )

    await next()
    expect(dialogText()).toContain('核对并保存')
    expect(dialogText()).toContain('草稿方案')
    expect(dialogText()).toContain('test_plan')
    expect(dialogText()).toContain('GPT X')
    expect(dialogText()).toContain('糖果算题')
    expect(dialogText()).toContain('可选 · 样本 5 / 最少 2')
    expect(mounted.emitted('submit')).toBeUndefined()

    await clickText('创建方案')
    const payload = submittedPayload()
    expect(payload.key).toBe('test_plan')
    expect(payload.expectedVersion).toBe(0)
    expect(payload.spec.name).toBe('草稿方案')
    expect(payload.spec.enabled).toBe(true)
    expect(payload.spec.selections).toHaveLength(1)
    const checks = payload.spec.selections[0]!.checks
    expect(checks.map((check) => check.kind)).toEqual(['availability', 'candy', 'cache_stability'])
    expect(checks.find((check) => check.kind === 'candy')).toEqual({
      kind: 'candy',
      required: false,
      samples: 5,
      minimum_samples: 2,
    })
  })

  it('前进和返回都保留草稿，不会把已填内容重置成默认值', async () => {
    await mountDialog()

    await setInput('quality-plan-name', '保留草稿')
    await submitWizard()
    await setInput('quality-plan-key', 'keep_draft')

    await clickText('上一步')
    expect((document.getElementById('quality-plan-name') as HTMLInputElement).value).toBe(
      '保留草稿',
    )

    await next()
    expect((document.getElementById('quality-plan-key') as HTMLInputElement).value).toBe(
      'keep_draft',
    )
  })
})

describe('正式方案向导：编辑旧版本', () => {
  it('无损往返非默认值；只改当前字段，保存仍沿用读取时的版本', async () => {
    const mounted = await mountDialog({ mode: 'edit', plan: editDetail(5) })

    expect((document.getElementById('quality-plan-name') as HTMLInputElement).value).toBe('旧方案')
    await next()
    await next()

    expect(dialogText()).toContain('当前对象 1 / 2')
    expect(
      (checkRoot('candy').querySelector('[data-testid="check-samples-candy"]') as HTMLElement)
        .textContent,
    ).toContain('样本 4 / 最少 2')

    // 切到第二条对象：旧方案里它只有可用性必测，其余测项保持未使用。
    await clickText('l2')
    expect(
      (checkRoot('availability').querySelector('[data-testid="check-samples-availability"]') as HTMLElement)
        .textContent,
    ).toContain('样本 1 / 最少 1')
    expect(checkRoot('candy').querySelector('[data-testid="check-samples-candy"]')).toBeNull()

    await next()
    expect(document.getElementById('quality-plan-enabled')!.getAttribute('data-state')).toBe(
      'checked',
    )
    await next()

    expect(dialogText()).toContain('已启用')
    expect(dialogText()).toContain('v5 → v6')
    expect(dialogText()).toContain('7 轮')
    expect(dialogText()).toContain('间隔 120 秒')
    expect(dialogText()).toContain('最小 300 秒')
    expect(dialogText()).toContain('样本 800 毫秒')
    expect(dialogText()).toContain('每 3600 秒')
    expect(dialogText()).toContain('并发 4')
    expect(dialogText()).toContain('每轮 16 请求')
    expect(dialogText()).toContain('40 次 · 200,000 tokens · ¥0.50')
    expect(dialogText()).toContain('缓存策略关闭')

    // 进入执行参数只改轮次，返回复核后其他值与预算都不变。
    await clickText('调整执行参数')
    expect((document.getElementById('quality-rounds') as HTMLInputElement).value).toBe('7')
    await setInput('quality-rounds', '8')
    await clickText('返回复核')

    expect(dialogText()).toContain('8 轮')
    expect(dialogText()).toContain('间隔 120 秒')
    expect(dialogText()).toContain('40 次 · 200,000 tokens · ¥0.50')

    // 回到名称改一个字，再回复核；其他步骤的草稿仍在。
    await clickText('修改名称')
    expect((document.getElementById('quality-plan-name') as HTMLInputElement).value).toBe('旧方案')
    await setInput('quality-plan-name', '旧方案改')
    await clickText('回到复核')
    expect(dialogText()).toContain('旧方案改')

    await clickText('保存为新版本')
    const payload = submittedPayload()
    expect(payload.key).toBe('p1')
    expect(payload.expectedVersion).toBe(5)
    expect(mounted.emitted('probe-version')).toBeUndefined()
    expect(payload.spec.name).toBe('旧方案改')
    expect(payload.spec.rounds).toBe(8)
    expect(payload.spec.interval_seconds).toBe(120)
    expect(payload.spec.minimum_observation_seconds).toBe(300)
    expect(payload.spec.sample_observation_ms).toBe(800)
    expect(payload.spec.periodic_seconds).toBe(3600)
    expect(payload.spec.maximum_concurrency).toBe(4)
    expect(payload.spec.round_requests).toBe(16)
    expect(payload.spec.round_timeout_seconds).toBe(20)
    expect(payload.spec.request_timeout_seconds).toBe(5)
    expect(payload.spec.cache_policy).toBeNull()
    expect(payload.spec.line_budget).toEqual({
      requests: 40,
      tokens: 200000,
      cost_micros_cny: 500000,
    })
    expect(payload.spec.plan_budget).toEqual({
      requests: 400,
      tokens: 4000000,
      cost_micros_cny: 6000000,
    })
    expect(payload.spec.selections).toHaveLength(2)
    expect(payload.spec.selections[0]!.checks.find((check) => check.kind === 'candy')).toEqual({
      kind: 'candy',
      required: false,
      samples: 4,
      minimum_samples: 2,
    })
    expect(payload.spec.selections[1]!.checks).toEqual([
      { kind: 'availability', required: true, samples: 1, minimum_samples: 1 },
    ])
  })
})

describe('正式方案向导：无效输入', () => {
  it('逐项指出错误并带回复核前的对应设置，不提前提交', async () => {
    const mounted = await mountDialog()

    await next()
    expect(dialogText()).toContain('请填写方案名称')
    expect(document.getElementById('quality-plan-key')).toBeNull()

    await setInput('quality-plan-name', '校验方案')
    await submitWizard()
    await setInput('quality-plan-key', 'Bad key')
    await next()
    expect(dialogText()).toContain('稳定键必须以小写字母开头')

    await setInput('quality-plan-key', 'good_key')
    await next()
    await next()
    expect(dialogText()).toContain('至少选择一条目录线路')

    await addFirstLine()
    await next()

    for (const kind of ['availability', 'candy', 'cache_stability'] as const) {
      await setCheckMode(kind, 'off')
    }
    await next()
    expect(dialogText()).toContain('每条线路至少选择一个测项')

    await setCheckMode('availability', 'required')
    await openCheckSamples('availability')
    await setCheckSamples('availability', '0', '1')
    await next()
    expect(dialogText()).toContain('样本数必须是 1–32 的整数')
    // 错误出现时样本输入仍在项内展开，用户不用猜是哪一个测项。
    expect(checkRoot('availability').querySelector('input[inputmode="numeric"]')).not.toBeNull()

    await setCheckSamples('availability', '1', '1')
    await next()
    await next()
    expect(dialogText()).toContain('核对并保存')
    expect(mounted.emitted('submit')).toBeUndefined()

    await clickText('调整预算与缓存')
    await setInput('quality-plan-requests', '0')
    await clickText('返回复核')

    expect(dialogText()).toContain('请求次数必须是 1–1,000,000 的整数')
    await clickText('去修改')
    expect(document.getElementById('quality-plan-requests')).not.toBeNull()
    expect(
      (document.getElementById('quality-plan-requests') as HTMLInputElement).getAttribute(
        'aria-invalid',
      ),
    ).toBe('true')
    expect(dialogText()).toContain('请求次数必须是 1–1,000,000 的整数')

    await setInput('quality-plan-requests', '300')
    await clickText('返回复核')
    await clickText('创建方案')

    const payload = submittedPayload()
    expect(payload.key).toBe('good_key')
    expect(payload.expectedVersion).toBe(0)
    expect(payload.spec.plan_budget.requests).toBe(300)
  })
})

describe('正式方案向导：冲突', () => {
  it('409 先读取服务端版本，再按新版本重提；键被占用时不覆盖', async () => {
    const conflict: SaveConflict = {
      key: 'p1',
      attemptedVersion: 3,
      serverVersion: null,
    }
    const mounted = await mountDialog({ mode: 'edit', plan: editDetail(3), conflict })

    for (let index = 0; index < 4; index += 1) await next()
    expect(dialogText()).toContain('版本冲突：草稿未被覆盖')
    expect(buttonByText('保存为新版本')!.disabled).toBe(true)

    await clickText('读取服务端版本')
    expect(mounted.emitted('probe-version')).toEqual([['p1']])

    await mounted.setProps({
      conflict: { key: 'p1', attemptedVersion: 3, serverVersion: 5 },
    })
    await settle()
    expect(dialogText()).toContain('服务端现为 v5')
    expect(buttonByText('保存为新版本')!.disabled).toBe(false)

    await clickText('保存为新版本')
    expect(submittedPayload().expectedVersion).toBe(5)

    await mounted.unmount()
    wrapper = null
    document.body.innerHTML = ''

    const taken = await mountDialog({
      conflict: { key: 'taken_key', attemptedVersion: 0, serverVersion: null },
    })
    await setInput('quality-plan-name', '占用键方案')
    await submitWizard()
    await setInput('quality-plan-key', 'taken_key')
    await next()
    await addFirstLine()
    await next()
    await next()
    await next()

    expect(dialogText()).toContain('稳定键已被占用')
    expect(buttonByText('创建方案')!.disabled).toBe(true)
    await clickText('去修改稳定键')
    expect(document.getElementById('quality-plan-key')).not.toBeNull()
    expect(taken.emitted('submit')).toBeUndefined()
  })
})
