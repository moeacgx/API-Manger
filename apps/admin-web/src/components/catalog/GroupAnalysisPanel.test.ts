import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { CatalogApiError } from '@/api/catalog'
import type { AnalyzeResult } from '@/api/taxonomy'
import type { AnalysisAttempt } from '@/composables/useGroupAnalysis'
import GroupAnalysisPanel from './GroupAnalysisPanel.vue'

const NOW = Date.parse('2026-12-02T12:00:00Z')

function result(expiresAt = '2026-12-03T00:00:00Z'): AnalyzeResult {
  const base = { kind: 'tag' as const, rule_version: 1, evidence_keys: [] as string[] }
  return {
    outcome: 'recorded',
    provider: 'deterministic_fixture',
    measured: false,
    response: {
      context_digest: 'd',
      schema: 'catalog.taxonomy.v1',
      site_id: 's1',
      group_id: 'g1',
      group_version: 3,
      policy_version: 5,
      decisions: [
        { ...base, key: 'codex_plus', verdict: 'match', confidence: 90, reason: '名称含 Plus', evidence_keys: ['group:g1:name'] },
        { ...base, key: 'codex_pro', verdict: 'no_match', confidence: 70, reason: '描述写明不含 Pro' },
        { ...base, key: 'codex_max', verdict: 'insufficient', confidence: 0, reason: '没有声明' },
      ],
    },
    receipt: { id: 'a1', expires_at: expiresAt },
  }
}

function attempt(over: Partial<AnalysisAttempt> = {}): AnalysisAttempt {
  return {
    groupId: 'g1',
    groupVersion: 3,
    policyVersion: 5,
    requestKey: 'k1',
    phase: 'accepted',
    error: null,
    result: result(),
    replaying: false,
    ...over,
  }
}

function mountPanel(props: Record<string, unknown> = {}) {
  return mount(GroupAnalysisPanel, {
    props: { attempt: null, policyVersion: 5, now: NOW, labels: { codex_plus: 'Codex Plus' }, ...props },
  })
}

describe('分类分析面板', () => {
  it('始终说明提供者是离线夹具、不是实测，也不会自动确认或试测', () => {
    const wrapper = mountPanel()
    expect(wrapper.text()).toContain('离线夹具')
    expect(wrapper.text()).toContain('不是实测')
    expect(wrapper.text()).toContain('不会自动')
  })

  it('还没有分析：点击“运行显式分析”发出 analyze；缺政策版本时禁用', async () => {
    const wrapper = mountPanel()
    const button = wrapper.get('button[data-action="analyze"]')
    expect(button.text()).toContain('运行显式分析')
    await button.trigger('click')
    expect(wrapper.emitted('analyze')).toHaveLength(1)
    const blocked = mountPanel({ policyVersion: null })
    expect(blocked.get('button[data-action="analyze"]').attributes('disabled')).toBeDefined()
    expect(blocked.text()).toContain('政策版本')
  })

  it('三态结论各有文字；理由与证据键原样显示；标签用显示名', () => {
    const wrapper = mountPanel({ attempt: attempt() })
    const text = wrapper.text()
    expect(text).toContain('建议匹配 · 置信度 90%')
    expect(text).toContain('建议不匹配 · 置信度 70%')
    expect(text).toContain('证据不足')
    expect(text).toContain('Codex Plus')
    expect(text).toContain('名称含 Plus')
    expect(text).toContain('group:g1:name')
  })

  it('本轮已过期：每条结论标为已过期，并说明不再支撑试测资格', () => {
    const wrapper = mountPanel({ attempt: attempt({ result: result('2026-12-02T11:00:00Z') }) })
    expect(wrapper.text()).toContain('已过期')
    expect(wrapper.text()).not.toContain('建议匹配 · 置信度')
  })

  it('结果未知：用同一操作键核对，按钮发出 analyze（键由状态层保持不变）', async () => {
    const wrapper = mountPanel({
      attempt: attempt({ phase: 'unknown', result: null, error: new CatalogApiError('network') }),
    })
    expect(wrapper.text()).toContain('结果未知')
    const button = wrapper.get('button[data-action="analyze"]')
    expect(button.text()).toContain('同一操作键核对')
    await button.trigger('click')
    expect(wrapper.emitted('analyze')).toHaveLength(1)
    expect(wrapper.find('button[data-action="analyze-new"]').exists()).toBe(false)
  })

  it('409：保留上一轮草案，要求人工重读，不提供继续提交', async () => {
    const wrapper = mountPanel({
      attempt: attempt({
        phase: 'conflict',
        error: new CatalogApiError('conflict', 409, '上下文已变化', 'stale_context'),
      }),
    })
    expect(wrapper.text()).toContain('版本冲突')
    expect(wrapper.text()).toContain('建议匹配 · 置信度 90%')
    expect(wrapper.find('button[data-action="analyze"]').exists()).toBe(false)
    await wrapper.get('button[data-action="reload"]').trigger('click')
    expect(wrapper.emitted('reload')).toHaveLength(1)
  })

  it('已有结果：另发新分析使用单独的按钮，发出 analyze-new', async () => {
    const wrapper = mountPanel({ attempt: attempt() })
    await wrapper.get('button[data-action="analyze-new"]').trigger('click')
    expect(wrapper.emitted('analyze-new')).toHaveLength(1)
  })

  it('发送中禁用按钮，避免重复提交', () => {
    const wrapper = mountPanel({ attempt: attempt({ phase: 'sending', result: null }) })
    expect(wrapper.get('button[data-action="analyze"]').attributes('disabled')).toBeDefined()
  })
})
