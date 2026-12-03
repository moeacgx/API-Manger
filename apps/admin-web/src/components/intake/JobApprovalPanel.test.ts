import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import type { ApprovalView, IntakeJob } from '@/api/intake'
import { IntakeApiError } from '@/api/intake'
import JobApprovalPanel from '@/components/intake/JobApprovalPanel.vue'
import type { ApprovalState } from '@/composables/useIntake'

// 展开详情的审批面板：
// - 读取是显式操作；手动任务没有入口。
// - 决定只对第一条未决定的合格任务开放；确认框绑定任务/模型/目标/版本。
// - 当前状态、历史任务与回读审计分区；结果不明与确定拒绝分开呈现。

const PLAN = {
  key: 'm1_simulation',
  version: 1,
  executor: 'deterministic_simulation',
  rounds: 1,
  checks: ['availability'] as IntakeJob['plan']['checks'],
}

function job(overrides: Partial<IntakeJob> = {}): IntakeJob {
  return {
    id: 'j1',
    source: 'rule',
    rule_id: 'r1',
    rule_version: 4,
    rule_snapshot: {
      id: 'r1',
      version: 4,
      deleted: false,
      name: 'Codex Plus 入库',
      enabled: true,
      tag_keys: ['codex_plus'],
      match_mode: 'any',
      allow_suggested_tags: false,
      max_multiplier: '0.30',
      plan: PLAN,
      target: { instance_id: 'demo-instance', group_id: 'g-plus' },
    },
    candidate: {
      line_id: 'l1',
      site_id: 's1',
      group_id: 'g1',
      model_key: 'simulation/pass',
      model_name: 'GPT-5',
      site_name: 'DragonAPI',
      group_name: 'Plus',
    },
    max_multiplier: '0.30',
    effective_multiplier: '0.20',
    plan: PLAN,
    created_at: '2026-12-01T08:00:00Z',
    status: 'passed_pending_confirmation',
    completed_rounds: 1,
    reasons: [],
    conflicts: [],
    simulated: true,
    label: '模拟执行结果',
    evidence: [],
    ...overrides,
  }
}

function approval(overrides: Partial<ApprovalView> = {}): ApprovalView {
  return {
    job_id: 'j1',
    version: 3,
    decision: null,
    simulated: true,
    task: null,
    audit: [],
    binding_audit: [],
    ...overrides,
  }
}

function ready(
  view: ApprovalView,
  submission: ApprovalState['submission'] = null,
): ApprovalState {
  return { phase: 'ready', view, error: null, submission }
}

function bodyButton(label: string): HTMLButtonElement | undefined {
  return [...document.querySelectorAll('button')].find(
    (button) => button.textContent?.trim() === label,
  ) as HTMLButtonElement | undefined
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('JobApprovalPanel：显式读取', () => {
  it('默认不预取，只有点击查看才请求', async () => {
    const wrapper = mount(JobApprovalPanel, {
      props: { job: job(), state: null, canDecide: false, roleHint: 'approver' },
    })

    expect(wrapper.text()).toContain('审批记录（模拟）')
    expect(wrapper.text()).toContain('尚未读取审批记录')
    expect(wrapper.emitted('load')).toBeUndefined()

    const viewButton = wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '查看审批记录')
    expect(viewButton).toBeTruthy()
    await viewButton!.trigger('click')
    await flushPromises()

    expect(wrapper.emitted('load')).toHaveLength(1)
    wrapper.unmount()
  })

  it('载入中显示状态；网络失败显示错误并可重新读取', async () => {
    const loading = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: { phase: 'loading', view: null, error: null, submission: null },
      },
    })
    expect(loading.text()).toContain('正在读取审批记录')
    loading.unmount()

    const failed = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: {
          phase: 'error',
          view: null,
          error: new IntakeApiError('network'),
          submission: null,
        },
      },
    })
    expect(failed.text()).toContain('无法连接后端')
    const retry = failed
      .findAll('button')
      .find((button) => button.text().trim() === '重新读取')
    expect(retry).toBeTruthy()
    await retry!.trigger('click')
    await flushPromises()
    expect(failed.emitted('load')).toHaveLength(1)
    failed.unmount()
  })

  it('手动任务没有审批入口', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: { job: job({ source: 'manual' }), state: null, canDecide: true },
    })

    expect(wrapper.find('[data-testid="job-approval"]').exists()).toBe(false)
    wrapper.unmount()
  })
})

describe('JobApprovalPanel：决定确认', () => {
  it('第一条未决定的合格任务经确认框提交一次，绑定任务/模型/目标/版本', async () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null })),
        canDecide: true,
        roleHint: 'approver',
      },
      attachTo: document.body,
    })
    await flushPromises()

    bodyButton('批准（模拟）')!.click()
    await flushPromises()
    expect(wrapper.emitted('decide')).toBeUndefined()

    const dialogText = document.body.textContent ?? ''
    expect(dialogText).toContain('确认批准（模拟）')
    expect(dialogText).toContain('j1')
    expect(dialogText).toContain('simulation/pass')
    expect(dialogText).toContain('demo-instance')
    expect(dialogText).toContain('g-plus')
    expect(dialogText).toContain('v3')
    expect(dialogText).toContain('不会发起真实下游请求')

    bodyButton('确认批准')!.click()
    await flushPromises()

    expect(wrapper.emitted('decide')).toEqual([['approve', 3]])
    wrapper.unmount()
  })

  it('拒绝走同一确认框，并提交 reject 与捕获版本', async () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 7, decision: null })),
        canDecide: true,
        roleHint: 'approver',
      },
      attachTo: document.body,
    })
    await flushPromises()

    bodyButton('拒绝（模拟）')!.click()
    await flushPromises()
    expect(document.body.textContent ?? '').toContain('确认拒绝（模拟）')

    bodyButton('确认拒绝')!.click()
    await flushPromises()
    expect(wrapper.emitted('decide')).toEqual([['reject', 7]])
    wrapper.unmount()
  })

  it('非第一条未决定任务不提供决定按钮', async () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null })),
        canDecide: false,
        roleHint: 'approver',
      },
    })

    expect(bodyButton('批准（模拟）')).toBeUndefined()
    expect(wrapper.text()).toContain('只有队列中第一条未决定')
    wrapper.unmount()
  })

  it('reader 只能查看，不提供决定按钮', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null })),
        canDecide: true,
        roleHint: 'reader',
      },
    })

    expect(bodyButton('批准（模拟）')).toBeUndefined()
    expect(wrapper.text()).toContain('当前角色仅可查看审批记录')
    wrapper.unmount()
  })

  it('规则快照缺少精确目标时省略写入口', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job({ rule_snapshot: null }),
        state: ready(approval({ version: 3, decision: null })),
        canDecide: true,
        roleHint: 'approver',
      },
    })

    expect(bodyButton('批准（模拟）')).toBeUndefined()
    expect(wrapper.text()).toContain('没有可核对的目标实例与分组')
    wrapper.unmount()
  })

  it('未达标任务不提供决定按钮', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job({ status: 'failed' }),
        state: ready(approval({ version: 3, decision: null })),
        canDecide: true,
        roleHint: 'approver',
      },
    })

    expect(bodyButton('批准（模拟）')).toBeUndefined()
    expect(wrapper.text()).toContain('只有规则来源、模拟执行且已达标待确认')
    wrapper.unmount()
  })
})

describe('JobApprovalPanel：当前状态与历史回读', () => {
  it('当前决定/版本与历史任务、审计分区展示', async () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(
          approval({
            version: 4,
            decision: 'approve',
            task: {
              approval_version: 1,
              status: 'succeeded',
              attempts: 2,
              reason: 'simulated_ok',
              simulated: true,
            },
            audit: [
              {
                approval_version: 1,
                instance_id: 7,
                event: 'approve',
                details: {
                  actor_id: 3,
                  rule_version: 4,
                  plan_version: 1,
                  model: 'simulation/pass',
                  simulated: true,
                },
              },
            ],
            binding_audit: [
              {
                binding_id: 'b1',
                operation_id: 'op1',
                state: 'succeeded',
                instance: 'demo-instance',
                group: 'g-plus',
                model: 'simulation/pass',
                approval_version: 1,
                rule_version: 4,
                plan_version: 1,
                simulated: true,
              },
            ],
          }),
        ),
        canDecide: false,
        roleHint: 'reader',
      },
    })

    const text = wrapper.text()
    expect(text).toContain('当前审批状态')
    expect(text).toContain('v4')
    expect(text).toContain('批准')
    expect(text).toContain('最近模拟绑定任务（历史回读）')
    expect(text).toContain('模拟写入完成')
    expect(text).toContain('历史审计回读')
    expect(text).toContain('审批事件 · 批准')
    expect(text).toContain('模拟绑定')
    expect(text).toContain('不代表真实下游绑定')
    expect(bodyButton('批准（模拟）')).toBeUndefined()
    wrapper.unmount()
  })

  it('结果不明与确定拒绝分开呈现', async () => {
    const unknown = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null }), {
          phase: 'unknown',
          decision: 'approve',
          expectedVersion: 3,
          acceptedVersion: null,
          error: new IntakeApiError('timeout'),
          reverified: false,
        }),
      },
    })
    expect(unknown.text()).toContain('暂未收到审批回执')
    expect(unknown.text()).toContain('重新读取审批状态')
    expect(unknown.text()).not.toContain('服务端已确认')
    expect(bodyButton('批准（模拟）')).toBeUndefined()
    expect(unknown.text()).toContain('尚未通过重新读取确认')
    const reload = unknown
      .findAll('button')
      .find((button) => button.text().trim() === '重新读取审批状态')
    expect(reload).toBeTruthy()
    await reload!.trigger('click')
    await flushPromises()
    expect(unknown.emitted('load')).toHaveLength(1)
    unknown.unmount()

    const rejected = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null }), {
          phase: 'rejected',
          decision: 'approve',
          expectedVersion: 3,
          acceptedVersion: null,
          error: new IntakeApiError('forbidden', 403),
          reverified: false,
        }),
      },
    })
    expect(rejected.text()).toContain('没有执行这个操作的权限')
    expect(rejected.text()).toContain('403 不会结束当前会话')
    expect(rejected.text()).not.toContain('服务端已确认')
    rejected.unmount()
  })

  it('重新读取确认后仍未决定才恢复决定入口', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null }), {
          phase: 'unknown',
          decision: 'approve',
          expectedVersion: 3,
          acceptedVersion: null,
          error: new IntakeApiError('network'),
          reverified: true,
        }),
        canDecide: true,
        roleHint: 'approver',
      },
    })

    expect(wrapper.text()).toContain('已重新读取服务端当前状态')
    const approve = wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '批准（模拟）')
    expect(approve).toBeTruthy()
    wrapper.unmount()
  })

  it('已确认回执显示结果版本，并明确仍是模拟', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 4, decision: 'approve' }), {
          phase: 'accepted',
          decision: 'approve',
          expectedVersion: 3,
          acceptedVersion: 4,
          error: null,
          reverified: false,
        }),
      },
    })

    const text = wrapper.text()
    expect(text).toContain('本次提交已确认')
    expect(text).toContain('v4')
    expect(text).toContain('只创建本地模拟绑定任务')
    expect(text).toContain('不会向任何下游实例发起真实请求')
    expect(bodyButton('批准（模拟）')).toBeUndefined()
    wrapper.unmount()
  })
})

describe('JobApprovalPanel：评审修正（重新读取与回执分离）', () => {
  it.each([
    ['409 版本冲突', new IntakeApiError('conflict', 409), '规则版本已变化'],
    ['403 权限不足', new IntakeApiError('forbidden', 403), '没有执行这个操作的权限'],
  ])('%s 提供显式重新读取，且不自动提交', async (_label, error, title) => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null }), {
          phase: 'rejected',
          decision: 'approve',
          expectedVersion: 3,
          error,
          reverified: false,
          acceptedVersion: null,
        }),
        canDecide: true,
        roleHint: 'approver',
      },
    })

    expect(wrapper.text()).toContain(title)
    expect(wrapper.text()).toContain('没有创建模拟绑定任务')
    expect(wrapper.text()).toContain('403 不会结束当前会话')
    expect(wrapper.emitted('decide')).toBeUndefined()
    expect(bodyButton('批准（模拟）')).toBeUndefined()

    const reload = wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '重新读取审批状态')
    expect(reload).toBeTruthy()
    await reload!.trigger('click')
    await flushPromises()
    expect(wrapper.emitted('load')).toHaveLength(1)
    expect(wrapper.emitted('decide')).toBeUndefined()
    wrapper.unmount()
  })

  it('重新读取后仍未决定，确认只触发一次决定提交', async () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 3, decision: null }), {
          phase: 'rejected',
          decision: 'approve',
          expectedVersion: 3,
          error: new IntakeApiError('conflict', 409),
          reverified: true,
          acceptedVersion: null,
        }),
        canDecide: true,
        roleHint: 'approver',
      },
      attachTo: document.body,
    })
    await flushPromises()

    expect(bodyButton('批准（模拟）')).toBeTruthy()
    bodyButton('批准（模拟）')!.click()
    await flushPromises()
    bodyButton('确认批准')!.click()
    await flushPromises()

    expect(wrapper.emitted('decide')).toEqual([['approve', 3]])
    expect(wrapper.emitted('decide')).toHaveLength(1)
    wrapper.unmount()
  })

  it('已接受回执与之后读取的当前视图分开显示', async () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 5, decision: 'reject' }), {
          phase: 'accepted',
          decision: 'approve',
          expectedVersion: 3,
          error: null,
          reverified: false,
          acceptedVersion: 4,
        }),
        canDecide: false,
        roleHint: 'approver',
      },
    })

    const text = wrapper.text()
    expect(text).toContain('本次提交已确认')
    expect(text).toContain('审批版本 v4')
    expect(text).toContain('当前服务端状态已是 v5')
    expect(text).toContain('拒绝')
    expect(bodyButton('批准（模拟）')).toBeUndefined()

    const refresh = wrapper
      .findAll('button')
      .find((button) => button.text().trim() === '刷新当前审批状态')
    expect(refresh).toBeTruthy()
    await refresh!.trigger('click')
    await flushPromises()
    expect(wrapper.emitted('load')).toHaveLength(1)
    expect(wrapper.emitted('decide')).toBeUndefined()
    wrapper.unmount()
  })

  it('ready 状态不会自动读取或自动提交', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 0, decision: null })),
        canDecide: true,
        roleHint: 'approver',
      },
    })

    expect(wrapper.emitted('load')).toBeUndefined()
    expect(wrapper.emitted('decide')).toBeUndefined()
    expect(
      wrapper.findAll('button').some((button) => button.text().trim() === '刷新审批记录'),
    ).toBe(true)
    wrapper.unmount()
  })

  it('已接受的拒绝决定不声称创建绑定任务', () => {
    const wrapper = mount(JobApprovalPanel, {
      props: {
        job: job(),
        state: ready(approval({ version: 1, decision: 'reject' }), {
          phase: 'accepted',
          decision: 'reject',
          expectedVersion: 0,
          acceptedVersion: 1,
          error: null,
          reverified: false,
        }),
        canDecide: false,
        roleHint: 'approver',
      },
    })

    const text = wrapper.text()
    expect(text).toContain('本次提交已确认')
    expect(text).toContain('拒绝')
    expect(text).toContain('服务端没有创建模拟绑定任务')
    expect(text).not.toContain('只创建本地模拟绑定任务')
    wrapper.unmount()
  })
})
