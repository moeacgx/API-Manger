import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type {
  EvidenceItem,
  VisibleEvidenceItem,
  Operation,
  PlanDetail,
  PlanSpec,
  QualityApi,
  QualityJob,
  PublicTargetSnapshot,
} from '@/api/quality'
import { QualityApiError } from '@/api/quality'
import type { ComparisonApi } from '@/api/quality-comparison'
import { buildResponse, cedarScenario } from '@/api/quality-comparison-fixtures'
import QualityPage from '@/components/quality/QualityPage.vue'

// DOM 回归：同组一过一不过、缺证据不显示资格、版本冲突保留草稿、
// 重放不造第二次执行、只读/无权限与窄屏可读结构。

// 「近 7 天」按本地今天计算：只冻结 Date，保留真实定时器，证据日期不随运行日漂移。
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] })
  vi.setSystemTime(new Date(2026, 11, 3, 12, 0, 0))
})
afterEach(() => {
  vi.useRealTimers()
})

function spec(): PlanSpec {
  return {
    name: '文本可用性与缓存',
    enabled: true,
    selections: [
      {
        line_id: 'l1',
        group_id: 'g1',
        checks: [{ kind: 'availability', required: true, samples: 1, minimum_samples: 1 }],
      },
      {
        line_id: 'l2',
        group_id: 'g1',
        checks: [{ kind: 'availability', required: true, samples: 1, minimum_samples: 1 }],
      },
    ],
    rounds: 3,
    interval_seconds: 60,
    minimum_observation_seconds: 120,
    sample_observation_ms: 500,
    periodic_seconds: null,
    maximum_concurrency: 2,
    round_requests: 8,
    round_timeout_seconds: 10,
    request_timeout_seconds: 3,
    line_budget: { requests: 30, tokens: 122880, cost_micros_cny: 300000 },
    plan_budget: { requests: 300, tokens: 1228800, cost_micros_cny: 3000000 },
    cache_policy: null,
  }
}

function detail(version = 2, name = '文本可用性与缓存'): PlanDetail {
  return {
    key: 'p1',
    version,
    spec: { ...spec(), name },
    reserved: { requests: 4, tokens: 8192, cost_micros_cny: 40 },
  }
}

function snapshot(lineId: string, model: string): PublicTargetSnapshot {
  // 与后端 presentation::snapshot 白名单一致：只有这四个字段。
  return {
    binding: {
      line_id: lineId,
      group_id: 'g1',
      request_model: model,
      expected_model: `${model}-2026`,
      mapping_version: 'm1',
    },
    source: 'authorized_trial',
    registration_version: 3,
    expires_at: '2026-12-31T00:00:00Z',
  }
}

function job(overrides: Partial<QualityJob> & Pick<QualityJob, 'id' | 'line_id'>): QualityJob {
  return {
    plan_key: 'p1',
    plan_version: 2,
    round: 4,
    status: 'completed',
    reason: 'checks_not_passed',
    fence: 7,
    snapshot: null,
    reserved: { requests: 3, tokens: 6144, cost_micros_cny: 30 },
    ...overrides,
  }
}

function operation(items: QualityJob[]): Operation {
  return { id: 'op1', type: 'formal_quality', items }
}

function evidenceItem(overrides: Partial<VisibleEvidenceItem> = {}): VisibleEvidenceItem {
  const snap = snapshot('l1', 'GPT X')
  return {
    id: 1,
    job_id: 'j1',
    line_id: 'l1',
    round: 1,
    source: 'authorized_trial',
    outcome: 'passed',
    snapshot: snap,
    evidence: {
      binding: snap.binding,
      source: 'authorized_trial',
      executor_version: 'exec-1',
      plan_key: 'p1',
      plan_version: '2',
      round: 1,
      started_at_ms: Date.parse('2026-12-01T10:00:00Z'),
      ended_at_ms: Date.parse('2026-12-01T10:00:02Z'),
      duration_ms: 2000,
      maximum_duration_ms: 10000,
      outcome: 'passed',
      checks: [
        {
          kind: 'availability',
          check_version: '1',
          sample_bank_version: 'fixed-v1',
          required: true,
          outcome: 'passed',
          reason: 'measured',
          samples: [
            {
              sample_id: 'sample-1',
              started_at_ms: 1,
              ended_at_ms: 2,
              latency_ms: 120,
              request_attempted: true,
              request_started_at_ms: 1,
              request_ended_at_ms: 2,
              outcome: 'passed',
              reason: 'measured',
              http_status: 200,
              response_sha256: 'abcdef0123456789',
              cached_tokens: 0,
              prompt_tokens: 12,
              score: null,
            },
          ],
          statistics: {
            attempted: 1,
            successful: 1,
            cache_fields_present: 1,
            cache_hits: 0,
            minimum_latency_ms: 120,
            maximum_latency_ms: 120,
            observation_ms: 500,
          },
        },
      ],
      requests_used: 1,
      qualifies_for_intake: false,
    },
    recorded_at: '2026-12-01T10:00:00Z',
    ...overrides,
  }
}

function makeApi(overrides: Partial<Record<keyof QualityApi, ReturnType<typeof vi.fn>>> = {}) {
  return {
    fetchPlans: vi.fn().mockResolvedValue({
      items: [{ key: 'p1', version: 2 }],
      next_after: 'p1',
      limit: 100,
    }),
    fetchPlan: vi.fn().mockResolvedValue(detail()),
    savePlan: vi.fn(),
    enqueuePlan: vi.fn(),
    fetchOperation: vi.fn(),
    fetchJob: vi.fn(),
    cancelJob: vi.fn(),
    fetchEvidence: vi.fn().mockResolvedValue({ items: [], next_after: null, limit: 50 }),
    fetchCandidate: vi.fn(),
    ...overrides,
  }
}

function asApi(api: ReturnType<typeof makeApi>): QualityApi {
  return api as unknown as QualityApi
}

async function settle() {
  await flushPromises()
  await flushPromises()
}

function dialogText(): string {
  return Array.from(document.querySelectorAll('[data-slot="dialog-content"]'))
    .map((element) => element.textContent ?? '')
    .join('\n')
}

function buttonByText(text: string, root: ParentNode = document): HTMLButtonElement | undefined {
  return Array.from(root.querySelectorAll('button')).find(
    (button) => (button.textContent ?? '').trim() === text,
  )
}

async function mountPage(api: ReturnType<typeof makeApi>) {
  const wrapper = mount(QualityPage, {
    props: { api: asApi(api) },
    attachTo: document.body,
  })
  await settle()
  return wrapper
}

/** 方案编辑、预算与手动执行是结果页角落里的次要入口；默认首屏只看证据与结果。 */
async function chooseTest(wrapper: Awaited<ReturnType<typeof mountPage>>, name: string) {
  const button = wrapper.get('[aria-label="选择测试项目"]').findAll('button').find(item => item.text() === name)!
  await button.trigger('click')
  await settle()
  expect(button.attributes('aria-pressed')).toBe('true')
}

async function openPlans(wrapper: Awaited<ReturnType<typeof mountPage>>) {
  const entry = wrapper.find('[data-testid="plans-entry"]')
  expect(entry.exists()).toBe(true)
  await entry.trigger('click')
  await settle()
}

async function backToResults(wrapper: Awaited<ReturnType<typeof mountPage>>) {
  const back = wrapper.find('[data-testid="results-entry"]')
  expect(back.exists()).toBe(true)
  await back.trigger('click')
  await settle()
}

describe('模型测试页：同组线路各自独立', () => {
  it('一条通过一条未通过时分开显示，候选只出现在服务端返回的那条线路', async () => {
    const passed = job({
      id: 'j1',
      line_id: 'l1',
      reason: 'rounds_completed',
      snapshot: snapshot('l1', 'GPT X'),
    })
    const failed = job({
      id: 'j2',
      line_id: 'l2',
      reason: 'checks_not_passed',
      snapshot: snapshot('l2', 'GPT Y'),
    })
    const op = operation([passed, failed])
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
      fetchCandidate: vi.fn((jobId: string) =>
        jobId === 'j1'
          ? Promise.resolve({
              status: 'pending_confirmation',
              candidate: {
                job_id: 'j1',
                line_id: 'l1',
                plan_key: 'p1',
                plan_version: 2,
                rule_version: 'quality-candidate-v1',
                evidence_ids: [11, 12, 13],
                snapshot: snapshot('l1', 'GPT X'),
                automatic_sync: false,
              },
              automatic_sync: false,
            })
          : Promise.resolve({
              status: 'insufficient_evidence',
              candidate: null,
              automatic_sync: false,
            }),
      ),
    })
    const wrapper = await mountPage(api)

    // 结果页显示历史所属方案，手动执行仍在方案管理中。
    expect(wrapper.findAll('option').some(option => option.text() === '文本可用性与缓存')).toBe(true)
    expect(wrapper.text()).not.toContain('手动执行')

    await openPlans(wrapper)
    expect(wrapper.text()).toContain('文本可用性与缓存')
    expect(wrapper.text()).toContain('已启用')

    const execute = wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '手动执行')
    expect(execute).toBeTruthy()
    await execute!.trigger('click')
    await settle()

    expect(api.enqueuePlan).toHaveBeenCalledTimes(1)
    const enqueueArgs = api.enqueuePlan.mock.calls[0]![1] as {
      expected_version: number
      operation_key: string
    }
    expect(enqueueArgs.expected_version).toBe(2)
    expect(enqueueArgs.operation_key.startsWith('manual:')).toBe(true)

    const table = wrapper.find('[data-testid="execution-table"]')
    expect(table.exists()).toBe(true)
    const rows = table.findAll('tbody tr')
    expect(rows).toHaveLength(2)
    expect(rows[0]!.text()).toContain('GPT X')
    expect(rows[0]!.text()).toContain('全部轮次已通过')
    expect(rows[1]!.text()).toContain('GPT Y')
    expect(rows[1]!.text()).toContain('有测项未通过')

    // 窄屏也有一份可读的行列表，主动作不依赖横向滚动。
    expect(wrapper.find('[data-testid="execution-list"]').exists()).toBe(true)

    const candidateButton = (row: (typeof rows)[number]) =>
      row.findAll('button').find((button) => button.text().trim() === '候选')

    await candidateButton(rows[0]!)!.trigger('click')
    await settle()
    expect(dialogText()).toContain('待管理员确认')
    expect(dialogText()).toContain('单线路候选证明')
    expect(dialogText()).toContain('否（服务端恒为 false）')

    buttonByText('关闭候选详情')?.click()
    await settle()
    expect(dialogText()).not.toContain('单线路候选证明')

    await candidateButton(rows[1]!)!.trigger('click')
    await settle()
    expect(dialogText()).toContain('证据不足')
    expect(dialogText()).toContain('同一线路同一冻结快照至少需要两轮连续通过')
    expect(dialogText()).not.toContain('单线路候选证明')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('缺证据的任务不会显示为待确认', async () => {
    const op = operation([
      job({ id: 'j1', line_id: 'l1', reason: 'checks_not_passed', snapshot: snapshot('l1', 'GPT X') }),
    ])
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
      fetchCandidate: vi.fn().mockResolvedValue({
        status: 'insufficient_evidence',
        candidate: null,
        automatic_sync: false,
      }),
    })
    const wrapper = await mountPage(api)

    await openPlans(wrapper)
    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '手动执行')!
      .trigger('click')
    await settle()

    const row = wrapper.find('[data-testid="execution-table"] tbody tr')
    await row.findAll('button').find((button) => button.text().trim() === '候选')!.trigger('click')
    await settle()

    expect(dialogText()).toContain('证据不足')
    expect(dialogText()).not.toContain('待管理员确认')
    expect(dialogText()).toContain('服务端没有返回候选证明')

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：版本冲突', () => {
  it('保存 409 时保留草稿；读取服务端版本后才按新版本重提，且不产生执行', async () => {
    const api = makeApi({
      savePlan: vi
        .fn()
        .mockRejectedValueOnce(new QualityApiError('conflict', 409))
        .mockResolvedValueOnce({ key: 'p1', version: 6, spec: { ...spec(), name: '草稿新名字' } }),
    })
    const wrapper = await mountPage(api)

    await openPlans(wrapper)
    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '编辑')
      ?.trigger('click')
    await settle()

    const input = document.getElementById('quality-plan-name') as HTMLInputElement | null
    expect(input).toBeTruthy()
    input!.value = '草稿新名字'
    input!.dispatchEvent(new Event('input'))
    await settle()

    // 向导主线：名称 → 测试对象 → 测项 → 启用 → 复核；保存只发生在复核页。
    for (let step = 0; step < 4; step += 1) {
      buttonByText('下一步')?.click()
      await settle()
    }
    expect(document.getElementById('quality-plan-name')).toBeNull()

    buttonByText('保存为新版本')?.click()
    await settle()

    expect(dialogText()).toContain('版本冲突：草稿未被覆盖')
    expect(dialogText()).toContain('草稿新名字')
    expect(api.enqueuePlan).not.toHaveBeenCalled()

    // 回到名称步骤仍能看到未提交的草稿，再回到复核继续处理冲突。
    buttonByText('修改名称')?.click()
    await settle()
    expect((document.getElementById('quality-plan-name') as HTMLInputElement).value).toBe(
      '草稿新名字',
    )
    buttonByText('回到复核')?.click()
    await settle()

    api.fetchPlan.mockResolvedValueOnce(detail(5, '服务端方案'))
    buttonByText('读取服务端版本')?.click()
    await settle()
    expect(dialogText()).toContain('服务端现为 v5')

    buttonByText('保存为新版本')?.click()
    await settle()

    const lastSave = api.savePlan.mock.calls.at(-1) as [
      string,
      { expected_version: number; spec: PlanSpec },
    ]
    expect(lastSave[0]).toBe('p1')
    expect(lastSave[1].expected_version).toBe(5)
    expect(lastSave[1].spec.name).toBe('草稿新名字')
    expect(api.savePlan).toHaveBeenCalledTimes(2)

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：执行回执', () => {
  it('回执未确认时按原操作键重放，不换键', async () => {
    const op = operation([
      job({ id: 'j1', line_id: 'l1', status: 'completed', reason: 'rounds_completed' }),
    ])
    const api = makeApi({
      enqueuePlan: vi
        .fn()
        .mockRejectedValueOnce(new QualityApiError('network'))
        .mockResolvedValueOnce(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
    })
    const wrapper = await mountPage(api)

    await openPlans(wrapper)
    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '手动执行')!
      .trigger('click')
    await settle()
    expect(wrapper.text()).toContain('执行回执未确认')

    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '按原操作键重放')!
      .trigger('click')
    await settle()

    const calls = api.enqueuePlan.mock.calls
    expect(calls).toHaveLength(2)
    const first = calls[0]![1] as { operation_key: string }
    const second = calls[1]![1] as { operation_key: string }
    expect(second.operation_key).toBe(first.operation_key)
    expect(wrapper.find('[data-testid="execution-table"]').exists()).toBe(true)

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('未配置的线路显示“已阻止”，不伪装成失败或通过', async () => {
    const op = operation([
      job({ id: 'j1', line_id: 'l1', status: 'blocked', reason: 'not_configured', round: 1 }),
    ])
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
    })
    const wrapper = await mountPage(api)

    await openPlans(wrapper)
    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '手动执行')!
      .trigger('click')
    await settle()

    const row = wrapper.find('[data-testid="execution-table"] tbody tr')
    expect(row.text()).toContain('已阻止')
    expect(row.text()).toContain('验证器或测项未配置')
    expect(row.text()).not.toContain('通过')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('登录失效时显示会话错误，不提供无意义的重试', async () => {
    const api = makeApi({
      fetchPlan: vi.fn().mockRejectedValue(new QualityApiError('unauthorized', 401)),
    })
    const wrapper = await mountPage(api)

    expect(wrapper.text()).toContain('登录已失效')
    expect(wrapper.findAll('button').some((button) => button.text().trim() === '重试')).toBe(
      false,
    )

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('无权限时只显示范围问题，不提供执行入口', async () => {
    const api = makeApi({
      fetchPlan: vi.fn().mockRejectedValue(new QualityApiError('forbidden', 403)),
    })
    const wrapper = await mountPage(api)

    expect(wrapper.text()).toContain('没有这个方案的范围权限')
    expect(
      wrapper.findAll('button').some((button) => button.text().trim() === '手动执行'),
    ).toBe(false)

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：证据', () => {
  it('夹具证据明确标注非实测；证据行可按窄屏阅读', async () => {
    const fixture = evidenceItem({
      source: 'protocol_fixture',
      snapshot: snapshot('l1', 'GPT X'),
    })
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({
        items: [fixture],
        next_after: 1,
        limit: 50,
      }),
    })
    const wrapper = await mountPage(api)

    const table = wrapper.find('[data-testid="evidence-table"]')
    expect(table.exists()).toBe(true)
    expect(table.text()).toContain('协议夹具 · 非实测')
    expect(wrapper.find('[data-testid="evidence-list"]').exists()).toBe(true)
    // 混合各渠道的每日总柱图已被「渠道质量对比」取代：页内不再有按日柱图。
    await wrapper.findAll('button').find(button => button.text() === '渠道对比')!.trigger('click')
    expect(wrapper.find('[data-testid="channel-comparison"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="kind-chart"]').exists()).toBe(false)

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('没有证据时给出可辨认的空态，而不是零样本结论', async () => {
    const wrapper = await mountPage(makeApi())

    expect(wrapper.text()).toContain('当前没有证据')
    expect(wrapper.text()).toContain('执行被阻止时不会产生轮次')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('测试类型页签只统计该测项：通过率按完成样本计算，其它类型被筛掉', async () => {
    const passed = evidenceItem({ id: 1 })
    const failedCache = evidenceItem({ id: 2, round: 2, outcome: 'failed' })
    failedCache.evidence = {
      ...failedCache.evidence,
      outcome: 'failed',
      checks: [
        {
          ...failedCache.evidence.checks[0]!,
          kind: 'cache_stability',
          outcome: 'failed',
          reason: 'cache_miss',
          statistics: {
            attempted: 4,
            successful: 1,
            cache_fields_present: 4,
            cache_hits: 0,
            minimum_latency_ms: 120,
            maximum_latency_ms: 400,
            observation_ms: 900,
          },
        },
      ],
    }
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({ items: [passed, failedCache], next_after: null, limit: 50 }),
    })
    const wrapper = await mountPage(api)

    // 顶部统一选择测项，历史沿用当前选择。
    const tabs = wrapper.get('[aria-label="选择测试项目"]').findAll('button').map(button => button.text())
    expect(tabs.some((text) => text.startsWith('可用性'))).toBe(true)
    expect(tabs).toContain('缓存')
    expect(tabs.some((text) => text.startsWith('全部'))).toBe(false)
    expect(wrapper.find('[data-testid="evidence-table"] tbody').findAll('tr')).toHaveLength(1)
    expect(wrapper.find('[data-testid="evidence-table"]').text()).toContain('可用性 结果')

    await chooseTest(wrapper, '缓存')

    const body = wrapper.find('[data-testid="evidence-table"] tbody')
    expect(body.findAll('tr')).toHaveLength(1)
    // 通过 0 / 完成 1，样本取该测项的尝试数；不把另一测项算进来。
    expect(wrapper.find('[data-testid="evidence-table"]').text()).toContain('缓存稳定性 结果')
    expect(wrapper.text()).toContain('通过 0 / 完成 1')
    expect(wrapper.text()).toContain('样本 4 次')
    expect(wrapper.text()).toContain('0%')

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：公开白名单回执', () => {
  it('只有四个快照字段的任务不显示未授权，也不虚构版本或计费数值', async () => {
    const op = operation([
      job({
        id: 'j1',
        line_id: 'l1',
        status: 'running',
        reason: 'claimed',
        round: 2,
        snapshot: snapshot('l1', 'GPT X'),
      }),
    ])
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
    })
    const wrapper = await mountPage(api)

    await openPlans(wrapper)
    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '手动执行')!
      .trigger('click')
    await settle()

    await wrapper
      .find('[data-testid="execution-table"] tbody tr button[aria-expanded]')
      .trigger('click')
    await settle()

    const detailText = wrapper.find('[data-testid="job-detail"]').text()
    expect(detailText).toContain('正式授权实测')
    expect(detailText).toContain('GPT X-2026')
    expect(detailText).toContain('登记版本 3')
    expect(detailText).toContain('3 次')
    expect(detailText).toContain('栅栏')
    for (const bad of ['未授权', '未记录', 'NaN', 'undefined', '目录线路', '计费与令牌上界', '分类 ', '微元']) {
      expect(detailText, bad).not.toContain(bad)
    }
    // 回执里没有“授权”字段：来源标签只解释来源，不推断当前是否有权。
    expect(detailText).not.toContain('已授权')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('没有快照的任务按服务端原因展示，不统称未登记', async () => {
    const op = operation([
      job({ id: 'j1', line_id: 'l1', status: 'blocked', reason: 'scope_changed', snapshot: null, round: 1 }),
      job({ id: 'j2', line_id: 'l2', status: 'blocked', reason: 'target_not_registered', snapshot: null, round: 1 }),
    ])
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
    })
    const wrapper = await mountPage(api)
    await openPlans(wrapper)
    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '手动执行')!
      .trigger('click')
    await settle()

    const toggles = wrapper.findAll('[data-testid="execution-table"] tbody tr button[aria-expanded]')
    await toggles[0]!.trigger('click')
    await settle()
    let text = wrapper.find('[data-testid="job-detail"]').text()
    expect(text).toContain('登记范围已变化')
    expect(text).not.toContain('线路未登记为受信目标')

    await toggles[0]!.trigger('click')
    await wrapper
      .findAll('[data-testid="execution-table"] tbody tr button[aria-expanded]')[1]!
      .trigger('click')
    await settle()
    text = wrapper.find('[data-testid="job-detail"]').text()
    expect(text).toContain('线路未登记为受信目标')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('scope_changed 候选要求重新核对范围并改版，且没有自动同步', async () => {
    const op = operation([
      job({ id: 'j1', line_id: 'l1', status: 'completed', reason: 'rounds_completed', snapshot: null }),
    ])
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
      fetchCandidate: vi
        .fn()
        .mockResolvedValue({ status: 'scope_changed', candidate: null, automatic_sync: false }),
    })
    const wrapper = await mountPage(api)
    await openPlans(wrapper)
    await wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '手动执行')!
      .trigger('click')
    await settle()
    await wrapper
      .find('[data-testid="execution-table"] tbody tr')
      .findAll('button')
      .find((button) => button.text().trim() === '候选')!
      .trigger('click')
    await settle()

    const text = dialogText()
    expect(text).toContain('登记范围已变化')
    expect(text).toContain('重新核对线路、分组与实例范围')
    expect(text).toContain('显式改版')
    expect(text).toContain('没有自动同步')
    expect(text).not.toContain('待管理员确认')
    expect(text).not.toContain('单线路候选证明')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('一页里含可见与隐藏历史证据：列表、趋势、详情与分页都正常，隐藏行不计入统计', async () => {
    const visible = evidenceItem({ id: 1 })
    // 后端越界历史回执：source/snapshot/evidence 全部 null，outcome 固定 insufficient_evidence。
    const hidden: EvidenceItem = {
      id: 2,
      job_id: 'j-hidden',
      line_id: 'l-hidden',
      round: 1,
      source: null,
      outcome: 'insufficient_evidence',
      snapshot: null,
      evidence: null,
      recorded_at: '2026-12-01T10:05:00Z',
    }
    const later = evidenceItem({ id: 3, recorded_at: '2026-12-01T10:10:00Z' })
    const api = makeApi({
      fetchEvidence: vi
        .fn()
        .mockResolvedValueOnce({ items: [visible, hidden], next_after: 2, limit: 2 })
        .mockResolvedValueOnce({ items: [later], next_after: 3, limit: 2 }),
    })
    const wrapper = await mountPage(api)

    // 可见行在「可用性」页签；隐藏行不属于任何测试类型，只在「其他记录」页签。
    const table = wrapper.find('[data-testid="evidence-table"]')
    expect(table.exists()).toBe(true)
    const visibleRows = table.findAll('tbody tr')
    expect(visibleRows).toHaveLength(1)
    expect(visibleRows[0]!.text()).not.toContain('无可展示证据')

    // 统计只含可见行；隐藏行单独说明。
    expect(wrapper.find('[data-testid="hidden-evidence-note"]').text()).toContain('1 条记录无可展示证据')
    expect(wrapper.find('[data-testid="kind-summary"]').text()).toContain('通过 1 / 完成 1')

    const otherTab = wrapper.findAll('[role="tab"]').find((tab) => tab.text().startsWith('其他记录'))!
    await otherTab.trigger('click')
    expect(wrapper.find('[data-testid="kind-summary"]').exists()).toBe(false)
    const hiddenRows = wrapper.find('[data-testid="evidence-table"]').findAll('tbody tr')
    expect(hiddenRows).toHaveLength(1)
    expect(hiddenRows[0]!.text()).toContain('无可展示证据')
    expect(hiddenRows[0]!.text()).not.toContain('0 / 0')
    expect(hiddenRows[0]!.text()).not.toContain('正式授权实测')
    expect(hiddenRows[0]!.text()).toContain('l-hidden')

    // 隐藏行详情：明确无可展示证据，不从行 ID 反推来源。
    await hiddenRows[0]!.findAll('button').find((button) => button.text().trim() === '详情')!.trigger('click')
    await settle()
    let drawer = dialogText()
    expect(drawer).toContain('没有可展示的证据')
    expect(drawer).not.toContain('正式授权实测')
    buttonByText('关闭证据详情')?.click()
    await settle()

    // 可见行详情照常。
    await wrapper.findAll('[role="tab"]').find((tab) => tab.text().startsWith('可用性'))!.trigger('click')
    const row = wrapper.find('[data-testid="evidence-table"]').findAll('tbody tr')[0]!
    await row.findAll('button').find((button) => button.text().trim() === '详情')!.trigger('click')
    await settle()
    drawer = dialogText()
    expect(drawer).toContain('正式授权实测')
    expect(drawer).toContain('sample-1')
    expect(drawer).not.toContain('排队')
    buttonByText('关闭证据详情')?.click()
    await settle()

    // 分页：后续页照常合入，游标沿用隐藏行 id。
    await wrapper
      .findAll('button')
      .find((button) => button.text().includes('加载更晚的证据'))!
      .trigger('click')
    await settle()
    expect(api.fetchEvidence.mock.calls[1]![1]).toMatchObject({ after: 2 })
    expect(wrapper.find('[data-testid="evidence-table"]').findAll('tbody tr')).toHaveLength(2)

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：默认结果优先', () => {
  it('首屏先给模型卡片；测项趋势、逐轮证据与样本明细收进「每次运行」次级视图', async () => {
    const passed = evidenceItem({ id: 1 })
    const failedCache = evidenceItem({ id: 2, round: 2, outcome: 'failed' })
    failedCache.evidence = {
      ...failedCache.evidence,
      outcome: 'failed',
      checks: [
        {
          ...failedCache.evidence.checks[0]!,
          kind: 'cache_stability',
          outcome: 'failed',
          reason: 'cache_miss',
          statistics: {
            attempted: 4,
            successful: 1,
            cache_fields_present: 4,
            cache_hits: 0,
            minimum_latency_ms: 120,
            maximum_latency_ms: 400,
            observation_ms: 900,
          },
        },
      ],
    }
    const api = makeApi({
      fetchEvidence: vi
        .fn()
        .mockResolvedValue({ items: [passed, failedCache], next_after: null, limit: 50 }),
    })
    const wrapper = await mountPage(api)

    // 默认停在结果视图：没有整行的「证据与结果 / 方案与执行」大页签，也没有整行「当前方案」卡；
    // 方案管理只是一个小入口，视图里没有渲染执行入口。
    const tabTexts = wrapper.findAll('[role="tab"]').map((tab) => tab.text())
    expect(tabTexts.some((text) => text.includes('证据与结果'))).toBe(false)
    expect(tabTexts.some((text) => text.includes('方案与执行'))).toBe(false)
    expect(wrapper.text()).not.toContain('当前方案')
    const entry = wrapper.find('[data-testid="plans-entry"]')
    expect(entry.exists()).toBe(true)
    expect(entry.element.tagName).toBe('BUTTON')
    expect(entry.text()).toContain('管理方案')
    expect(wrapper.find('[data-testid="results-entry"]').exists()).toBe(false)
    for (const label of ['手动执行', '编辑', '停用']) {
      expect(
        wrapper.findAll('button').some((button) => button.text().trim() === label),
        label,
      ).toBe(false)
    }

    // 默认首屏是模型卡片：一张卡只代表一个精确渠道/分组/模型/来源。
    expect(wrapper.find('[data-testid="model-cards"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-testid="model-card"]').length).toBeGreaterThan(0)

    // 测项趋势、逐轮证据与样本明细仍在同一页，但收进可展开的次级视图；
    // 展开后原有的测试类型、通过率与运行记录都可达。
    const rounds = wrapper.get('[data-testid="round-evidence"]')
    expect(rounds.element.tagName).toBe('DETAILS')
    expect((rounds.element as HTMLDetailsElement).open).toBe(true)
    expect(rounds.text()).toContain('每次运行与逐轮证据')
    expect(rounds.find('[data-testid="kind-summary"]').exists()).toBe(true)
    expect(rounds.find('[data-testid="evidence-table"]').exists()).toBe(true)
    expect(rounds.text()).toContain('可用性')
    expect(wrapper.get('[aria-label="选择测试项目"]').text()).toContain('缓存')
    await rounds.find('summary').trigger('click')
    expect((rounds.element as HTMLDetailsElement).open).toBe(false)
    await rounds.find('summary').trigger('click')
    expect((wrapper.get('[data-testid="round-evidence"]').element as HTMLDetailsElement).open).toBe(true)
    // 卡片在逐轮证据之前，默认视线先落在模型结果上。
    expect(
      wrapper.get('[data-testid="model-cards"]').element.compareDocumentPosition(rounds.element) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy()

    // 两种测试类型各自独立：可用性 1/1、缓存 0/1，任何页签都不出现合并后的 50%。
    const summaryText = () => wrapper.find('[data-testid="kind-summary"]').text()
    expect(summaryText()).toContain('100%')
    expect(summaryText()).toContain('通过 1 / 完成 1')
    expect(summaryText()).not.toContain('50%')
    await chooseTest(wrapper, '缓存')
    expect(summaryText()).toContain('0%')
    expect(summaryText()).toContain('通过 0 / 完成 1')
    expect(summaryText()).toContain('样本 4 次')
    expect(summaryText()).not.toContain('50%')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('页名只由外壳标题承担：首屏不再重复“模型测试”大标题，说明仍保留', async () => {
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({ items: [evidenceItem()], next_after: null, limit: 50 }),
    })
    const wrapper = await mountPage(api)

    const headings = wrapper.findAll('h1, h2').map((node) => node.text().trim())
    expect(headings).not.toContain('模型测试')
    // 证据区仍有自己的区块标题，与页名区分。
    expect(headings).toContain('证据与运行记录')
    // 边界短句仍可见；统计口径与执行细则收进帮助入口。
    expect(wrapper.text()).toContain('通过只成为「待确认候选」')
    expect(wrapper.text()).not.toContain('各测项独立统计')
    await wrapper.get('button[aria-label="统计口径与执行边界：说明"]').trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(document.body.textContent).toContain('各测项独立统计')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('次级方案页签仍可到达，保留版本、计划预算与执行门禁', async () => {
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({ items: [evidenceItem()], next_after: null, limit: 50 }),
    })
    const wrapper = await mountPage(api)
    await openPlans(wrapper)

    expect(wrapper.text()).toContain('文本可用性与缓存')
    expect(wrapper.text()).toContain('计划预算')
    expect(wrapper.text()).toContain('手动执行')
    expect(wrapper.text()).toContain('编辑')
    expect(wrapper.text()).toContain('停用')
    // 证据面板只属于结果视图，切换后不并排出现；方案视图仍有返回结果的入口。
    expect(wrapper.find('[data-testid="evidence-table"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="plans-entry"]').exists()).toBe(false)

    // 回到结果视图仍是同一方案的证据，且不再长出整行方案卡。
    await backToResults(wrapper)
    expect(wrapper.text()).not.toContain('当前方案')
    expect(wrapper.find('[data-testid="evidence-table"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="plans-entry"]').exists()).toBe(true)

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('中等宽度布局不依赖超视口表宽：表格只在容器够宽时出现，其余用卡片列表', async () => {
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({ items: [evidenceItem()], next_after: null, limit: 50 }),
    })
    const wrapper = await mountPage(api)

    const table = wrapper.get('[data-testid="evidence-table"]')
    const list = wrapper.get('[data-testid="evidence-list"]')
    // 任何断点都不能给表格固定的超宽最小宽度（原先 52rem 的最小宽度在约 807px 时撑出整页横向滚动）。
    expect(table.classes().some((name) => /(^|:)min-w-/.test(name))).toBe(false)
    expect(table.classes()).toContain('w-full')
    // 宽表按容器宽度（而非视口）切换：容器不够宽时隐藏表格、显示卡片列表。
    expect(table.classes()).toContain('hidden')
    expect(table.classes().some((name) => /^@\w+:table$/.test(name))).toBe(true)
    expect(list.classes().some((name) => /^@\w+:hidden$/.test(name))).toBe(true)
    expect(wrapper.get('[data-testid="evidence-runs"]').classes()).toContain('@container')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('未测、证据不足与不适用单列，不进入该测项的通过率分母', async () => {
    const passed = evidenceItem({ id: 1 })
    const insufficient = evidenceItem({ id: 2, round: 2, outcome: 'insufficient_evidence' })
    insufficient.evidence = {
      ...insufficient.evidence,
      outcome: 'insufficient_evidence',
      checks: [
        {
          ...insufficient.evidence.checks[0]!,
          outcome: 'insufficient_evidence',
          reason: 'samples_insufficient',
          statistics: {
            ...insufficient.evidence.checks[0]!.statistics,
            attempted: 3,
            successful: 1,
          },
        },
      ],
    }
    const notApplicable = evidenceItem({ id: 3, round: 3, outcome: 'not_applicable' })
    notApplicable.evidence = {
      ...notApplicable.evidence,
      outcome: 'not_applicable',
      checks: [
        {
          ...notApplicable.evidence.checks[0]!,
          outcome: 'not_applicable',
          reason: 'capability_absent',
        },
      ],
    }
    const notConfigured = evidenceItem({ id: 4, round: 4, outcome: 'not_configured' })
    notConfigured.evidence = {
      ...notConfigured.evidence,
      outcome: 'not_configured',
      checks: [
        {
          ...notConfigured.evidence.checks[0]!,
          outcome: 'not_configured',
          reason: 'check_not_configured',
        },
      ],
    }
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({
        items: [passed, insufficient, notApplicable, notConfigured],
        next_after: null,
        limit: 50,
      }),
    })
    const wrapper = await mountPage(api)

    // 通过率只算完成样本：1 通过 / 1 完成；其它三类单独计数。
    const summary = wrapper.find('[data-testid="kind-summary"]')
    expect(summary.text()).toContain('100%')
    expect(summary.text()).toContain('通过 1 / 完成 1')
    const counts = Object.fromEntries(
      summary.findAll('dl > div').map((cell) => [cell.find('dt').text(), cell.find('dd').text()]),
    )
    expect(counts).toEqual({ 未测: '1', 证据不足: '1', 不适用: '1' })

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：测项统计与渠道对比', () => {
  function failedAvailability(id: number, recordedAt: string): VisibleEvidenceItem {
    const item = evidenceItem({ id, round: id, outcome: 'failed', recorded_at: recordedAt })
    item.evidence = {
      ...item.evidence,
      outcome: 'failed',
      checks: [
        {
          ...item.evidence.checks[0]!,
          outcome: 'failed',
          reason: 'http_error',
          statistics: { ...item.evidence.checks[0]!.statistics, attempted: 2, successful: 0 },
        },
      ],
    }
    return item
  }

  it('不再有混合各渠道的每日总柱图；当前筛选的通过率仍只统计已加载记录', async () => {
    const day1 = evidenceItem({ id: 1, recorded_at: '2026-12-01T10:00:00Z' })
    const day2 = failedAvailability(2, '2026-12-02T10:00:00Z')
    const older = evidenceItem({ id: 3, round: 3, recorded_at: '2026-11-01T10:00:00Z' })
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({ items: [older, day1, day2], next_after: null, limit: 50 }),
    })
    const wrapper = await mountPage(api)

    expect(wrapper.find('[data-testid="kind-chart"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="round-evidence"] [data-day]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="evidence-table"]').findAll('tbody tr')).toHaveLength(3)
    expect(wrapper.find('[data-testid="kind-summary"]').text()).toContain('通过 2 / 完成 3')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('不同测试类型的统计各自独立，切换页签不会串数', async () => {
    const availability = evidenceItem({ id: 1, recorded_at: '2026-12-01T10:00:00Z' })
    const cache = evidenceItem({ id: 2, round: 2, outcome: 'failed', recorded_at: '2026-12-01T11:00:00Z' })
    cache.evidence = {
      ...cache.evidence,
      outcome: 'failed',
      checks: [{ ...cache.evidence.checks[0]!, kind: 'cache_stability', outcome: 'failed', reason: 'cache_miss' }],
    }
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({ items: [availability, cache], next_after: null, limit: 50 }),
    })
    const wrapper = await mountPage(api)

    expect(wrapper.find('[data-testid="kind-summary"]').text()).toContain('通过 1 / 完成 1')
    await chooseTest(wrapper, '缓存')
    expect(wrapper.find('[data-testid="kind-summary"]').text()).toContain('通过 0 / 完成 1')
    expect(wrapper.find('[data-testid="kind-summary"]').text()).not.toContain('下钻')

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：渠道质量对比联动', () => {
  it('对比里的逐轮证据复用既有证据抽屉；渠道入口只带精确站点 ID 转发给页面', async () => {
    const fetchChannelComparison = vi.fn<ComparisonApi['fetchChannelComparison']>(async (_key, base, drill) =>
      buildResponse(cedarScenario(), base, drill),
    )
    const api = makeApi({
      fetchEvidence: vi.fn().mockResolvedValue({ items: [evidenceItem({ id: 1 })], next_after: null, limit: 50 }),
    })
    const wrapper = mount(QualityPage, {
      props: {
        api: asApi(api),
        role: 'administrator',
        comparisonApi: { fetchChannelComparison },
        comparisonNow: () => new Date('2026-12-06T06:00:00Z'),
      },
      attachTo: document.body,
    })
    await settle()

    // 方案版本来自当前方案；口径来自已加载的证据。
    expect(fetchChannelComparison).not.toHaveBeenCalled()
    await wrapper.findAll('button').find(button => button.text() === '渠道对比')!.trigger('click')
    await settle()
    const base = fetchChannelComparison.mock.calls[0]![1]
    expect(base.planVersion).toBe(2)
    expect(base.checkKind).toBe('availability')
    expect(base.source).toBe('authorized_trial')

    await wrapper.find('[data-testid="comparison-ranking"] [data-channel="cedar"]').trigger('click')
    await settle()
    await wrapper.find('[data-testid="group-rounds"] summary').trigger('click')
    await wrapper.find('[data-testid="round-row"] button').trigger('click')
    await settle()
    expect(dialogText()).toContain('只读证据摘要')
    expect(dialogText()).toContain('正式授权实测')
    buttonByText('关闭证据详情')?.click()
    await settle()

    await wrapper.find('[data-testid="drill-group"] [data-testid="open-channel-edit"]').trigger('click')
    expect(wrapper.emitted('open-channel')).toEqual([[{ siteId: 'cedar', intent: 'edit' }]])

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})

describe('模型测试页：撤权前发起的历史分页不能解锁旧证据', () => {
  function deferred<T>() {
    let resolve!: (value: T) => void
    const promise = new Promise<T>((r) => {
      resolve = r
    })
    return { promise, resolve }
  }

  type Page = { items: VisibleEvidenceItem[]; next_after: number | null; limit: number }
  const page = (ids: number[]): Page => ({
    items: ids.map((id) => evidenceItem({ id, round: id })),
    next_after: ids[ids.length - 1]!,
    limit: 2,
  })

  async function setup() {
    const control = { revoked: false }
    const fetchChannelComparison = vi.fn<ComparisonApi['fetchChannelComparison']>(async (_key, base, drill) => {
      if (control.revoked) throw new QualityApiError('forbidden', 403)
      return buildResponse(cedarScenario(), base, { ...drill, limit: 5 })
    })
    const pendingMore = deferred<Page>()
    const fetchEvidence = vi
      .fn()
      .mockResolvedValueOnce(page([1, 2]))
      .mockImplementationOnce(() => pendingMore.promise)
      .mockResolvedValue(page([5, 6]))
    const api = makeApi({ fetchEvidence })
    const wrapper = mount(QualityPage, {
      props: {
        api: asApi(api),
        role: 'administrator',
        comparisonApi: { fetchChannelComparison },
        comparisonNow: () => new Date('2026-12-06T06:00:00Z'),
      },
      attachTo: document.body,
    })
    await settle()

    const details = () =>
      wrapper.findAll('[data-testid="evidence-table"] button').filter((button) => button.text() === '详情')
    const pageButton = (text: string) =>
      wrapper.findAll('button').find((button) => button.text().trim() === text)

    // 历史分页仍在途时进入对比下钻，打开逐轮证据。
    await pageButton('加载更晚的证据')!.trigger('click')
    await settle()
    expect(fetchEvidence).toHaveBeenCalledTimes(2)
    await pageButton('渠道对比')!.trigger('click')
    await settle()
    await wrapper.find('[data-testid="comparison-ranking"] [data-channel="cedar"]').trigger('click')
    await settle()
    await wrapper.get('[data-testid="group-rounds"] summary').trigger('click')
    await wrapper.get('[data-testid="round-row"] button').trigger('click')
    await settle()
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()

    // 撤权：对比读取 403，抽屉立即关闭。
    control.revoked = true
    await wrapper.get('[data-testid="load-more-evidence"]').trigger('click')
    await settle()
    expect(document.querySelector('[role="dialog"]')).toBeNull()
    await pageButton('测试记录')!.trigger('click')
    await settle()
    expect(wrapper.find('[data-testid="evidence-revoked-note"]').exists()).toBe(true)
    return { wrapper, details, pageButton, pendingMore, fetchEvidence, control }
  }

  it('撤权前发起的 loadMore 在撤权后返回 200 新数组：仍不能打开旧证据', async () => {
    const { wrapper, details, pendingMore } = await setup()

    pendingMore.resolve(page([3, 4]))
    await settle()

    // 旧请求已合入新数组、phase=ready、无错误——但请求代次早于撤权，门禁不能解开。
    expect(wrapper.findAll('[data-testid="evidence-table"] tbody tr')).toHaveLength(0)
    expect(wrapper.find('[data-testid="evidence-revoked-note"]').exists()).toBe(true)
    expect(details()).toHaveLength(0)
    const narrow = wrapper
      .findAll('[data-testid="evidence-list"] button')
      .filter((button) => button.text() === '查看证据')
    expect(narrow).toHaveLength(0)
    expect(wrapper.find('[data-testid="model-card"]').exists()).toBe(false)
    await settle()
    expect(document.querySelector('[role="dialog"]')).toBeNull()

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('撤权后明确发起并成功的完整历史刷新才解除阻断', async () => {
    const { wrapper, details, pageButton, pendingMore, fetchEvidence, control } = await setup()

    // 旧分页先于刷新返回：仍阻断。
    pendingMore.resolve(page([3, 4]))
    await settle()
    expect(wrapper.find('[data-testid="evidence-revoked-note"]').exists()).toBe(true)

    // 授权恢复后，用户明确刷新整份历史，成功返回后才解锁（对比读取仍 403 时会再次撤权）。
    control.revoked = false
    await pageButton('刷新')!.trigger('click')
    await settle()
    expect(fetchEvidence).toHaveBeenCalledTimes(3)
    expect(wrapper.find('[data-testid="evidence-revoked-note"]').exists()).toBe(false)
    await details()[0]!.trigger('click')
    await settle()
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('撤权后刷新仍在途时旧分页返回：被新读取取代，不解锁；刷新成功后才解锁', async () => {
    const { wrapper, details, pageButton, pendingMore, control } = await setup()

    control.revoked = false
    await pageButton('刷新')!.trigger('click')
    pendingMore.resolve(page([3, 4]))
    await settle()
    // 此刻只有刷新的结果可能解锁；刷新成功返回后才允许重开。
    expect(wrapper.find('[data-testid="evidence-revoked-note"]').exists()).toBe(false)
    await details()[0]!.trigger('click')
    await settle()
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})
