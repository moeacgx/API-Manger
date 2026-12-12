import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { IntakeRule } from '@/api/intake'
import IntakeRulesPanel from '@/components/intake/IntakeRulesPanel.vue'
import type { ListState } from '@/composables/useIntake'
import { UNSPECIFIED_GROUP_NAME, groupRules } from '@/lib/intake-format'

// 聚焦验证「用途 → 下游实例 → 目标分组」的浏览结构：
// 同一实例下的两个目标分组各自折叠，其它实例、其它用途和未指定分组互不影响。

const PLAN: IntakeRule['plan'] = {
  key: 'm1_simulation',
  version: 1,
  executor: 'deterministic_simulation',
  rounds: 3,
  checks: ['availability', 'text_authenticity'],
}

function target(
  instanceId: string,
  groupId: string | null,
  names: { instance?: string; group?: string } = {},
): IntakeRule['target'] {
  return {
    instance_id: instanceId,
    group_id: groupId,
    ...(names.instance ? { instance_name: names.instance } : {}),
    ...(names.group ? { group_name: names.group } : {}),
  } as unknown as IntakeRule['target']
}

function rule(id: string, overrides: Partial<IntakeRule> = {}): IntakeRule {
  return {
    id,
    version: 1,
    name: `规则 ${id}`,
    enabled: true,
    tag_keys: ['codex_plus'],
    match_mode: 'any',
    allow_suggested_tags: false,
    max_multiplier: '0.30',
    plan: { ...PLAN },
    target: target('instance-1', 'demo_codex_review'),
    ...overrides,
  }
}

/** 目录分类：codex_* 归 codex，claude_* 归 claude；其余不可解析。 */
function categoryOf(tagKey: string): string | null {
  if (tagKey.startsWith('claude')) return 'claude'
  if (tagKey.startsWith('codex')) return 'codex'
  return null
}

function sampleRules(): IntakeRule[] {
  return [
    rule('r-review', { target: target('instance-1', 'demo_codex_review') }),
    rule('r-backup', { target: target('instance-1', 'demo_codex_backup') }),
    rule('r-other-instance', { target: target('instance-2', 'demo_codex_review') }),
    rule('r-unspecified', { target: target('instance-1', null) }),
    rule('r-claude', {
      tag_keys: ['claude_max'],
      target: target('instance-1', 'demo_codex_review'),
    }),
  ]
}

function readyState(items: IntakeRule[]): ListState<IntakeRule> {
  return { phase: 'ready', items, total: items.length, page: 1, limit: 25, error: null }
}

/** v-show 隐藏的是分组内容容器，逐个祖先检查 display。 */
function hiddenByVShow(element: Element): boolean {
  let node: Element | null = element
  while (node) {
    if (node instanceof HTMLElement && node.style.display === 'none') return true
    node = node.parentElement
  }
  return false
}

describe('groupRules：用途 → 下游实例 → 目标分组', () => {
  it('同一实例下的两个目标分组各自成组，未指定分组独立呈现', () => {
    const groups = groupRules(sampleRules(), categoryOf)
    const codex = groups.find((group) => group.purposeKey === 'codex')!
    expect(codex.instances.map((instance) => instance.instanceId)).toEqual([
      'instance-1',
      'instance-2',
    ])

    const instance1 = codex.instances.find((instance) => instance.instanceId === 'instance-1')!
    expect(instance1.groups.map((group) => [group.groupId, group.groupName])).toEqual([
      ['demo_codex_review', 'demo_codex_review'],
      ['demo_codex_backup', 'demo_codex_backup'],
      [null, UNSPECIFIED_GROUP_NAME],
    ])

    const byId = (id: string | null) => instance1.groups.find((group) => group.groupId === id)!
    expect(byId('demo_codex_review').rules.map((item) => item.id)).toEqual(['r-review'])
    expect(byId('demo_codex_backup').rules.map((item) => item.id)).toEqual(['r-backup'])
    expect(byId(null).rules.map((item) => item.id)).toEqual(['r-unspecified'])
  })

  it('其它实例的同名分组与其它用途的同名分组都不串身份', () => {
    const groups = groupRules(sampleRules(), categoryOf)
    const codex = groups.find((group) => group.purposeKey === 'codex')!
    const instance2 = codex.instances.find((instance) => instance.instanceId === 'instance-2')!
    expect(instance2.groups).toHaveLength(1)
    expect(instance2.groups[0]!.groupId).toBe('demo_codex_review')
    expect(instance2.groups[0]!.rules.map((item) => item.id)).toEqual(['r-other-instance'])

    const claude = groups.find((group) => group.purposeKey === 'claude')!
    const claudeInstance = claude.instances.find((instance) => instance.instanceId === 'instance-1')!
    expect(claudeInstance.groups.map((group) => group.groupId)).toEqual(['demo_codex_review'])
    expect(claudeInstance.groups[0]!.rules.map((item) => item.id)).toEqual(['r-claude'])
  })

  it('有可读名称时显示名称，没有名称时保留稳定标识', () => {
    const named = groupRules(
      [
        rule('r-named', {
          target: target('instance-1', 'demo_codex_review', {
            instance: '实例一号',
            group: '评审分组',
          }),
        }),
      ],
      categoryOf,
    )
    const instance = named[0]!.instances[0]!
    expect(instance.instanceName).toBe('实例一号')
    expect(instance.groups[0]!.groupName).toBe('评审分组')

    const plain = groupRules([rule('r-plain')], categoryOf)
    expect(plain[0]!.instances[0]!.instanceName).toBe('instance-1')
    expect(plain[0]!.instances[0]!.groups[0]!.groupName).toBe('demo_codex_review')
  })

  it('已逻辑删除的规则不进入浏览结构', () => {
    const groups = groupRules([rule('r-gone', { deleted: true })], categoryOf)
    expect(groups).toEqual([])
  })
})

describe('IntakeRulesPanel：目标分组独立折叠', () => {
  it('同一实例下折叠一个目标分组，另一个仍展开', async () => {
    const rules = sampleRules()
    const wrapper = mount(IntakeRulesPanel, {
      props: { state: readyState(rules), groups: groupRules(rules, categoryOf), purposeKey: null },
    })

    const codexSection = wrapper
      .findAll('section')
      .find((section) => section.attributes('aria-label') === '用途 codex')!
    const instance1 = codexSection.find('div[aria-label="目标实例 instance-1"]')
    const header = (name: string) =>
      instance1
        .findAll('button')
        .find(
          (button) =>
            button.attributes('aria-expanded') !== undefined && button.text().includes(name),
        )!
    const tableOf = (button: ReturnType<typeof header>) =>
      button.element.parentElement!.querySelector('[data-testid="rule-rows"]')!

    const review = header('demo_codex_review')
    const backup = header('demo_codex_backup')
    expect(review.attributes('aria-expanded')).toBe('true')
    expect(backup.attributes('aria-expanded')).toBe('true')

    await review.trigger('click')

    expect(review.attributes('aria-expanded')).toBe('false')
    expect(backup.attributes('aria-expanded')).toBe('true')
    expect(hiddenByVShow(tableOf(review))).toBe(true)
    expect(hiddenByVShow(tableOf(backup))).toBe(false)
    wrapper.unmount()
  })

  it('同一实例、同一分组在不同用途下分别折叠', async () => {
    const rules = sampleRules()
    const wrapper = mount(IntakeRulesPanel, {
      props: { state: readyState(rules), groups: groupRules(rules, categoryOf), purposeKey: null },
    })

    const sections = wrapper.findAll('section')
    const codexSection = sections.find((section) => section.attributes('aria-label') === '用途 codex')!
    const claudeSection = sections.find((section) => section.attributes('aria-label') === '用途 claude')!

    const codexReview = codexSection
      .find('div[aria-label="目标实例 instance-1"]')
      .findAll('button')
      .find(
        (button) =>
          button.attributes('aria-expanded') !== undefined &&
          button.text().includes('demo_codex_review'),
      )!
    const claudeReview = claudeSection
      .find('div[aria-label="目标实例 instance-1"]')
      .findAll('button')
      .find(
        (button) =>
          button.attributes('aria-expanded') !== undefined &&
          button.text().includes('demo_codex_review'),
      )!

    await codexReview.trigger('click')

    expect(codexReview.attributes('aria-expanded')).toBe('false')
    expect(claudeReview.attributes('aria-expanded')).toBe('true')
    expect(hiddenByVShow(claudeSection.find('[data-testid="rule-rows"]').element)).toBe(false)
    wrapper.unmount()
  })

  it('未指定分组与具体分组互不影响', async () => {
    const rules = sampleRules()
    const wrapper = mount(IntakeRulesPanel, {
      props: { state: readyState(rules), groups: groupRules(rules, categoryOf), purposeKey: null },
    })

    const instance1 = wrapper
      .findAll('section')
      .find((section) => section.attributes('aria-label') === '用途 codex')!
      .find('div[aria-label="目标实例 instance-1"]')
    const header = (name: string) =>
      instance1
        .findAll('button')
        .find(
          (button) =>
            button.attributes('aria-expanded') !== undefined && button.text().includes(name),
        )!
    const tableOf = (button: ReturnType<typeof header>) =>
      button.element.parentElement!.querySelector('[data-testid="rule-rows"]')!

    const unspecified = header(UNSPECIFIED_GROUP_NAME)
    const review = header('demo_codex_review')
    expect(unspecified).toBeTruthy()

    await unspecified.trigger('click')

    expect(unspecified.attributes('aria-expanded')).toBe('false')
    expect(hiddenByVShow(tableOf(unspecified))).toBe(true)
    expect(hiddenByVShow(tableOf(review))).toBe(false)
    expect(instance1.text()).toContain('实例内全部目标分组')
    wrapper.unmount()
  })

  it('其它实例的同名分组单独折叠', async () => {
    const rules = sampleRules()
    const wrapper = mount(IntakeRulesPanel, {
      props: { state: readyState(rules), groups: groupRules(rules, categoryOf), purposeKey: null },
    })

    const codexSection = wrapper
      .findAll('section')
      .find((section) => section.attributes('aria-label') === '用途 codex')!
    const headerIn = (instance: string) =>
      codexSection
        .find(`div[aria-label="目标实例 ${instance}"]`)
        .findAll('button')
        .find(
          (button) =>
            button.attributes('aria-expanded') !== undefined &&
            button.text().includes('demo_codex_review'),
        )!
    const tableOf = (button: ReturnType<typeof headerIn>) =>
      button.element.parentElement!.querySelector('[data-testid="rule-rows"]')!

    const instance1Review = headerIn('instance-1')
    const instance2Review = headerIn('instance-2')
    await instance1Review.trigger('click')

    expect(hiddenByVShow(tableOf(instance1Review))).toBe(true)
    expect(hiddenByVShow(tableOf(instance2Review))).toBe(false)
    wrapper.unmount()
  })
})

describe('IntakeRulesPanel：计数只来自已读取规则', () => {
  it('用途胶囊、分类标题与分组行分别显示规则数和启用数', async () => {
    const rules = [
      rule('r-on', { target: target('instance-1', 'demo_codex_review') }),
      rule('r-off', { enabled: false, target: target('instance-1', 'demo_codex_review') }),
      rule('r-claude', {
        tag_keys: ['claude_max'],
        target: target('instance-1', 'demo_codex_review'),
      }),
    ]
    const wrapper = mount(IntakeRulesPanel, {
      props: { state: readyState(rules), groups: groupRules(rules, categoryOf), purposeKey: null },
    })

    const chips = wrapper.get('[role="group"][aria-label="按用途浏览规则"]').findAll('button')
    expect(chips[0]!.text()).toContain('全部')
    expect(chips[0]!.text()).toContain('3')
    const codexChip = chips.find((chip) => chip.text().includes('codex'))!
    expect(codexChip.text()).toContain('2')
    const claudeChip = chips.find((chip) => chip.text().includes('claude'))!
    expect(claudeChip.text()).toContain('1')

    const codexSection = wrapper
      .findAll('section')
      .find((section) => section.attributes('aria-label') === '用途 codex')!
    expect(codexSection.text()).toContain('2 条规则 · 1 个下游实例')

    const groupHeader = codexSection
      .findAll('button')
      .find((button) => button.attributes('aria-expanded') !== undefined && button.text().includes('demo_codex_review'))!
    expect(groupHeader.text()).toContain('2 条规则')
    expect(groupHeader.text()).toContain('1 / 2 条已启用')
    wrapper.unmount()
  })

  it('浏览范围说明默认收起，避免重复解释占版面', async () => {
    const rules = sampleRules()
    const wrapper = mount(IntakeRulesPanel, {
      props: { state: readyState(rules), groups: groupRules(rules, categoryOf), purposeKey: null },
    })

    const details = wrapper.findAll('details').find((item) => item.text().includes('浏览范围说明'))!
    expect(details.exists()).toBe(true)
    expect(details.attributes('open')).toBeUndefined()
    expect(details.text()).toContain('只影响显示')
    wrapper.unmount()
  })
})
