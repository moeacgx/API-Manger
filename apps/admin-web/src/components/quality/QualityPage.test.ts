import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type {
  EvidenceItem,
  Operation,
  PlanDetail,
  PlanSpec,
  QualityApi,
  QualityJob,
  TargetSnapshot,
} from '@/api/quality'
import { QualityApiError } from '@/api/quality'
import QualityPage from '@/components/quality/QualityPage.vue'

// DOM 回归：同组一过一不过、缺证据不显示资格、版本冲突保留草稿、
// 重放不造第二次执行、只读/无权限与窄屏可读结构。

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

function snapshot(lineId: string, model: string): TargetSnapshot {
  return {
    binding: {
      line_id: lineId,
      group_id: 'g1',
      request_model: model,
      expected_model: `${model}-2026`,
      mapping_version: 'm1',
    },
    site_id: 's1',
    site_version: 1,
    line_version: 1,
    classification_version: 1,
    authorization_version: 1,
    quote_id: 'q1',
    registration_version: 1,
    instance_id: 1,
    upstream_target_id: 1,
    credential_id: 1,
    credential_version: 1,
    source: 'authorized_trial',
    authorized: true,
    periodic_allowed: false,
    validator_configured: true,
    credential_ready: true,
    request_token_ceiling: 4096,
    request_cost_micros_cny: 10,
    billing_version: 'b1',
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

function evidenceItem(overrides: Partial<EvidenceItem> = {}): EvidenceItem {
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
              concurrency_wait_ms: 0,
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

    buttonByText('保存为新版本')?.click()
    await settle()

    expect(dialogText()).toContain('版本冲突：草稿未被覆盖')
    expect((document.getElementById('quality-plan-name') as HTMLInputElement).value).toBe(
      '草稿新名字',
    )
    expect(api.enqueuePlan).not.toHaveBeenCalled()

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
    expect(wrapper.text()).toContain('仅当前已加载的分页证据')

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
})
