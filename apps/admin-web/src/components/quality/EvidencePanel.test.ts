import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import type {
  CheckEvidence,
  CheckKind,
  EvidenceItem,
  EvidenceSample,
  Outcome,
  Source,
  VisibleEvidenceItem,
} from '@/api/quality'
import type { fetchSites } from '@/api/catalog'
import { QualityApiError } from '@/api/quality'
import type { ComparisonApi } from '@/api/quality-comparison'
import { buildResponse, cedarScenario, loadedItem } from '@/api/quality-comparison-fixtures'
import EvidenceDrawer from '@/components/quality/EvidenceDrawer.vue'
import EvidencePanel from '@/components/quality/EvidencePanel.vue'
import type { EvidenceState } from '@/composables/useQuality'
import {
  DEFAULT_CARD_CHECKS,
  type PreferenceStorage,
} from '@/lib/quality-card'

// 面板集成：默认模型卡片；列表设置按账号持久化；渠道筛选提交 siteId
// 并在集成前明确标注本地收窄不完整；查看/编辑渠道只发出 ID 与意图。

function sample(partial: Partial<EvidenceSample> = {}): EvidenceSample {
  return {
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
    response_sha256: null,
    cached_tokens: null,
    prompt_tokens: 12,
    score: null,
    ...partial,
  }
}

function check(kind: CheckKind, partial: Partial<CheckEvidence> = {}): CheckEvidence {
  return {
    kind,
    check_version: '1',
    sample_bank_version: 'bank-v1',
    required: true,
    outcome: 'passed',
    reason: 'measured',
    samples: [],
    statistics: {
      attempted: 0,
      successful: 0,
      cache_fields_present: 0,
      cache_hits: 0,
      minimum_latency_ms: null,
      maximum_latency_ms: null,
      observation_ms: 0,
    },
    ...partial,
  }
}

interface ItemOptions {
  id?: number
  lineId?: string
  groupId?: string
  source?: Source
  round?: number
  recordedAt?: string
  checks?: CheckEvidence[]
  catalog?: unknown
  outcome?: Outcome
}

function item(options: ItemOptions = {}): VisibleEvidenceItem {
  const lineId = options.lineId ?? 'l1'
  const groupId = options.groupId ?? 'g1'
  const source = options.source ?? 'authorized_trial'
  const round = options.round ?? 1
  const binding = {
    line_id: lineId,
    group_id: groupId,
    request_model: `GPT ${groupId}`,
    expected_model: `GPT ${groupId}-2026`,
    mapping_version: 'm1',
  }
  return {
    id: options.id ?? 1,
    job_id: 'job-1',
    line_id: lineId,
    round,
    recorded_at: options.recordedAt ?? '2026-12-01T10:00:00Z',
    source,
    outcome: options.outcome ?? 'passed',
    snapshot: {
      binding,
      source,
      registration_version: 3,
      expires_at: '2026-12-31T00:00:00Z',
    },
    evidence: {
      binding,
      source,
      executor_version: 'exec-1',
      plan_key: 'p1',
      plan_version: '2',
      round,
      started_at_ms: 1,
      ended_at_ms: 2,
      duration_ms: 1,
      maximum_duration_ms: 10000,
      outcome: options.outcome ?? 'passed',
      checks: options.checks ?? [check('candy')],
      requests_used: 1,
      qualifies_for_intake: false,
    },
    ...(options.catalog !== undefined ? { catalog: options.catalog } : {}),
  } as unknown as VisibleEvidenceItem
}

function catalog(siteId: string, groupId: string) {
  return {
    site_id: siteId,
    site_name: `站点 ${siteId}`,
    group_id: groupId,
    group_name: `分组 ${groupId}`,
  }
}

function hiddenItem(): EvidenceItem {
  return {
    id: 99,
    job_id: 'hidden',
    line_id: 'l-hidden',
    round: 1,
    recorded_at: '2026-12-01T09:00:00Z',
    source: null,
    outcome: 'insufficient_evidence',
    snapshot: null,
    evidence: null,
  }
}

function evidenceState(
  items: EvidenceItem[],
  filters: EvidenceState['filters'] = { from: null, until: null, source: null },
  hasMore = false,
): EvidenceState {
  return {
    phase: 'ready',
    key: 'p1',
    items,
    nextAfter: null,
    hasMore,
    limit: 50,
    filters,
    error: null,
    loadingMore: false,
    requestSeq: 1,
    appliedSeq: 1,
    appliedFull: true,
  }
}

function memoryStorage(): PreferenceStorage & { data: Map<string, string> } {
  const data = new Map<string, string>()
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => {
      data.set(key, value)
    },
  }
}

function asFetcher(fn: ReturnType<typeof vi.fn>): typeof fetchSites {
  return fn as unknown as typeof fetchSites
}

function buttonByText(text: string): HTMLButtonElement | undefined {
  return Array.from(document.querySelectorAll('button')).find(
    (button) => (button.textContent ?? '').trim() === text,
  )
}

async function settle() {
  await nextTick()
  await flushPromises()
}

async function mountPanel(options: {
  items?: EvidenceItem[]
  filters?: EvidenceState['filters']
  owner?: string | null
  canEditChannel?: boolean
  storage?: PreferenceStorage
  fetcher?: ReturnType<typeof vi.fn>
  hasMore?: boolean
  comparisonApi?: ComparisonApi
} = {}) {
  const fetcher = options.fetcher ?? vi.fn().mockResolvedValue({ items: [], total: 0, page: 1, limit: 20 })
  const wrapper = mount(EvidencePanel, {
    props: {
      state: evidenceState(
        options.items ?? [
          item({ id: 1, catalog: catalog('s1', 'g1') }),
          item({ id: 2, lineId: 'l2', groupId: 'g2', catalog: catalog('s2', 'g2') }),
        ],
        options.filters,
        options.hasMore,
      ),
      lineNames: { l1: 'GPT g1', l2: 'GPT g2' },
      planVersion: 2,
      comparisonApi: options.comparisonApi,
      comparisonNow: () => new Date('2026-12-06T06:00:00Z'),
      preferenceOwner: options.owner === undefined ? '42' : options.owner,
      canEditChannel: options.canEditChannel ?? false,
      storage: options.storage,
      listSites: asFetcher(fetcher),
    },
    attachTo: document.body,
  })
  await settle()
  return { wrapper, fetcher }
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('证据面板：默认模型卡片', () => {
  it('首屏直接显示模型卡片，逐轮证据收进可展开的次级视图', async () => {
    const { wrapper } = await mountPanel()
    expect(wrapper.findAll('[data-testid="model-card"]')).toHaveLength(2)
    expect(wrapper.get('[data-testid="model-cards"]').text()).toContain('模型卡片')
    expect(wrapper.get('[data-testid="model-cards-summary"]').text()).toContain('2 张模型卡')

    const details = wrapper.get('[data-testid="round-evidence"]')
    expect(details.element.tagName).toBe('DETAILS')
    expect(details.text()).toContain('每次运行与逐轮证据')
    expect(details.findAll('[role="tab"]').length).toBeGreaterThan(0)
  })

  it('隐藏记录不进入模型卡片，仍明确提示留在「其他记录」', async () => {
    const { wrapper } = await mountPanel({
      items: [item({ id: 1, catalog: catalog('s1', 'g1') }), hiddenItem()],
    })
    expect(wrapper.findAll('[data-testid="model-card"]')).toHaveLength(1)
    expect(wrapper.get('[data-testid="hidden-evidence-note"]').text()).toContain('1 条记录无可展示证据')
  })
})

describe('证据面板：列表设置', () => {
  it('保存后按账号写入白名单偏好，并立即影响卡片列', async () => {
    const storage = memoryStorage()
    const items = [
      item({
        id: 1,
        catalog: catalog('s1', 'g1'),
        checks: [check('candy'), check('availability')],
      }),
    ]
    const first = await mountPanel({ items, storage, owner: '42' })
    // 默认不含可用性列。
    expect(first.wrapper.find('[data-check="availability"]').exists()).toBe(false)

    await first.wrapper.get('[data-testid="card-settings-open"]').trigger('click')
    await settle()
    ;(document.getElementById('card-check-availability') as HTMLElement).click()
    await settle()
    ;(buttonByText('保存') as HTMLButtonElement).click()
    await settle()

    expect(first.wrapper.find('[data-check="availability"]').exists()).toBe(true)
    const key = 'admin-web.quality-card-preferences.v1:42'
    expect(storage.data.has(key)).toBe(true)
    const saved = JSON.parse(storage.data.get(key)!) as { v: number; checks: string[] }
    expect(saved.v).toBe(1)
    expect(saved.checks).toContain('availability')
    expect(Object.keys(saved).sort()).toEqual(['checks', 'metrics', 'v'])

    first.wrapper.unmount()
    document.body.innerHTML = ''

    // 相同账号重新挂载后恢复。
    const second = await mountPanel({ items, storage, owner: '42' })
    expect(second.wrapper.find('[data-check="availability"]').exists()).toBe(true)
  })

  it('取消不写入；无账号不持久化', async () => {
    const storage = memoryStorage()
    const first = await mountPanel({ storage, owner: '42' })
    await first.wrapper.get('[data-testid="card-settings-open"]').trigger('click')
    await settle()
    ;(document.getElementById('card-check-availability') as HTMLElement).click()
    await settle()
    ;(buttonByText('取消') as HTMLButtonElement).click()
    await settle()
    expect(storage.data.size).toBe(0)

    first.wrapper.unmount()
    document.body.innerHTML = ''

    const anonymous = await mountPanel({ storage, owner: null })
    await anonymous.wrapper.get('[data-testid="card-settings-open"]').trigger('click')
    await settle()
    expect(document.querySelector('[data-testid="settings-no-owner"]')).toBeTruthy()
    ;(buttonByText('保存') as HTMLButtonElement).click()
    await settle()
    expect(storage.data.size).toBe(0)
  })
})

describe('证据面板：渠道筛选与渠道操作', () => {
  it('选择实际渠道后“应用筛选”发出 siteId，本地收窄并明确声明不完整', async () => {
    const noCatalog = item({ id: 3, lineId: 'l3', groupId: 'g3' })
    const { wrapper } = await mountPanel({
      items: [
        item({ id: 1, catalog: catalog('s1', 'g1') }),
        item({ id: 2, lineId: 'l2', groupId: 'g2', catalog: catalog('s2', 'g2') }),
        noCatalog,
      ],
    })
    expect(wrapper.findAll('[data-testid="model-card"]')).toHaveLength(3)

    await wrapper.get('[data-testid="channel-filter-trigger"]').trigger('click')
    await settle()
    await wrapper.get('[data-testid="channel-option-s1"]').trigger('click')
    await settle()
    ;(buttonByText('应用筛选') as HTMLButtonElement).click()
    await settle()

    const applyEvents = wrapper.emitted('apply') as unknown as [
      { siteId: string | null }[],
    ][]
    expect(applyEvents.at(-1)).toEqual([
      { from: null, until: null, source: null, siteId: 's1' },
    ])
    expect(wrapper.findAll('[data-testid="model-card"]')).toHaveLength(1)
    expect(wrapper.get('[data-testid="model-card"]').text()).toContain('分组 g1')
    const note = wrapper.get('[data-testid="local-site-filter-note"]')
    expect(note.text()).toContain('不代表该渠道的完整记录')
    expect(note.text()).toContain('另有 1 条属于其他渠道、1 条渠道无法核对')

    ;(buttonByText('清除筛选') as HTMLButtonElement).click()
    await settle()
    expect(wrapper.findAll('[data-testid="model-card"]')).toHaveLength(3)
    expect(wrapper.find('[data-testid="local-site-filter-note"]').exists()).toBe(false)
  })

  it('后端已带 siteId 时不再本地收窄，并说明仍只覆盖已加载页', async () => {
    const { wrapper } = await mountPanel({
      items: [
        item({ id: 1, catalog: catalog('s1', 'g1') }),
        item({ id: 2, lineId: 'l2', groupId: 'g2', catalog: catalog('s2', 'g2') }),
      ],
      filters: { from: null, until: null, source: null, siteId: 's1' } as EvidenceState['filters'],
    })
    expect(wrapper.findAll('[data-testid="model-card"]')).toHaveLength(2)
    expect(wrapper.find('[data-testid="local-site-filter-note"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="server-site-filter-note"]').text()).toContain('只覆盖已加载的分页证据')
    expect(wrapper.get('[data-testid="channel-filter-trigger"]').text()).toContain('站点 s1')
  })

  it('查看/编辑渠道只发出渠道 ID 与意图，编辑仅管理员可见', async () => {
    const { wrapper } = await mountPanel({ canEditChannel: true })
    const g1 = wrapper
      .findAll('[data-testid="model-card"]')
      .find((card) => card.text().includes('分组 g1'))!
    expect(g1.find('[data-testid="open-channel-edit"]').exists()).toBe(true)
    await g1.get('[data-testid="open-channel-groups"]').trigger('click')
    expect(wrapper.emitted('open-channel')?.at(-1)).toEqual([{ siteId: 's1', intent: 'groups' }])
    await g1.get('[data-testid="open-channel-edit"]').trigger('click')
    expect(wrapper.emitted('open-channel')?.at(-1)).toEqual([{ siteId: 's1', intent: 'edit' }])

    wrapper.unmount()
    document.body.innerHTML = ''

    const readonly = await mountPanel({ canEditChannel: false })
    expect(readonly.wrapper.find('[data-testid="open-channel-edit"]').exists()).toBe(false)
  })
})

describe('证据面板：渠道对比撤权与口径发现范围', () => {
  function revocableApi(limit = 5) {
    const state = { revoked: false }
    const fetchChannelComparison = vi.fn<ComparisonApi['fetchChannelComparison']>(async (_key, base, drill) => {
      if (state.revoked) throw new QualityApiError('forbidden', 403)
      return buildResponse(cedarScenario(), base, { ...drill, limit })
    })
    return { state, api: { fetchChannelComparison } satisfies ComparisonApi }
  }

  type Panel = Awaited<ReturnType<typeof mountPanel>>['wrapper']

  async function switchView(wrapper: Panel, name: '渠道对比' | '测试记录') {
    const button = wrapper.get('[aria-label="历史视图"]').findAll('button').find(b => b.text() === name)!
    await button.trigger('click')
    await settle()
    expect(button.attributes('aria-pressed')).toBe('true')
  }

  async function openChannel(wrapper: Panel) {
    await switchView(wrapper, '渠道对比')
    await wrapper.get('[data-testid="comparison-ranking"] [data-channel="cedar"]').trigger('click')
    await settle()
    await wrapper.get('[data-testid="group-rounds"] summary').trigger('click')
  }

  async function openComparisonRound(wrapper: Panel) {
    await openChannel(wrapper)
    await wrapper.get('[data-testid="round-row"] button').trigger('click')
    await settle()
  }

  it('逐轮证据抽屉已打开时，加载更多触发对比 403：父层 selected 与抽屉文本一并消失', async () => {
    const { state, api } = revocableApi()
    const { wrapper } = await mountPanel({ items: [loadedItem(1), loadedItem(2)], comparisonApi: api })
    await openComparisonRound(wrapper)
    const drawer = wrapper.getComponent(EvidenceDrawer)
    expect(drawer.props('item')).not.toBeNull()
    expect(document.body.textContent).toContain('第 1 轮证据')
    expect(document.body.textContent).toContain('p1 · v2')
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()

    state.revoked = true
    await wrapper.get('[data-testid="load-more-evidence"]').trigger('click')
    await settle()

    expect(wrapper.get('[data-testid="comparison-revoked"]').text()).toContain('读取授权已撤销或不足')
    expect(drawer.props('item')).toBeNull()
    expect(document.body.textContent).not.toContain('第 1 轮证据')
    expect(document.body.textContent).not.toContain('p1 · v2')
    expect(document.querySelector('[role="dialog"]')).toBeNull()
  })

  it('原有的逐轮证据抽屉同样随撤权关闭，不留下任何逐轮内容', async () => {
    const { state, api } = revocableApi()
    const { wrapper } = await mountPanel({ items: [loadedItem(1), loadedItem(2)], comparisonApi: api })
    const detail = wrapper.findAll('[data-testid="evidence-table"] button').find((button) => button.text() === '详情')!
    await detail.trigger('click')
    await settle()
    await openChannel(wrapper)
    expect(wrapper.getComponent(EvidenceDrawer).props('item')).not.toBeNull()

    state.revoked = true
    await wrapper.get('[data-testid="load-more-evidence"]').trigger('click')
    await settle()
    expect(wrapper.getComponent(EvidenceDrawer).props('item')).toBeNull()
    expect(document.body.textContent).not.toContain('第 1 轮证据')
  })

  describe.each([
    ['401', 'unauthorized', 401],
    ['403', 'forbidden', 403],
  ] as const)('对比读取 %s 撤权后阻断已缓存历史详情重开', (_label, kind, status) => {
    function revokedApi() {
      const state = { revoked: false }
      const fetchChannelComparison = vi.fn<ComparisonApi['fetchChannelComparison']>(async (_key, base, drill) => {
        if (state.revoked) throw new QualityApiError(kind, status)
        return buildResponse(cedarScenario(), base, { ...drill, limit: 5 })
      })
      return { state, api: { fetchChannelComparison } satisfies ComparisonApi }
    }

    async function revokeWithDrawerOpen() {
      const { state, api } = revokedApi()
      const items = [loadedItem(1), loadedItem(2)]
      const { wrapper } = await mountPanel({ items, comparisonApi: api })
      const detailButtons = () =>
        wrapper.findAll('[data-testid="evidence-table"] button').filter((button) => button.text() === '详情')
      const narrowButtons = () =>
        wrapper.findAll('[data-testid="evidence-list"] button').filter(button => button.text() === '查看证据')
      const cachedDetails = detailButtons()
      const cachedCards = narrowButtons()
      expect(cachedDetails).toHaveLength(2)
      expect(cachedCards).toHaveLength(2)
      await cachedDetails[0]!.trigger('click')
      await settle()
      await openChannel(wrapper)
      expect(wrapper.getComponent(EvidenceDrawer).props('item')).not.toBeNull()

      state.revoked = true
      await wrapper.get('[data-testid="load-more-evidence"]').trigger('click')
      await settle()
      expect(wrapper.getComponent(EvidenceDrawer).props('item')).toBeNull()
      expect(document.querySelector('[role="dialog"]')).toBeNull()
      expect(wrapper.find('[data-testid="comparison-ranking"]').exists()).toBe(false)
      expect(wrapper.get('[data-testid="comparison-revoked"]').text()).toContain('读取授权已撤销或不足')
      await switchView(wrapper, '测试记录')
      expect(wrapper.find('[data-testid="evidence-revoked-note"]').exists()).toBe(true)
      expect(detailButtons()).toHaveLength(0)
      expect(narrowButtons()).toHaveLength(0)
      return { wrapper, items, detailButtons, cachedDetails, cachedCards, state }
    }

    it('再次点击表格里已缓存的「详情」不会重新出现旧逐轮证据', async () => {
      const { wrapper, cachedDetails } = await revokeWithDrawerOpen()
      for (const button of cachedDetails) await button.trigger('click')
      await settle()
      expect(wrapper.getComponent(EvidenceDrawer).props('item')).toBeNull()
      expect(document.body.textContent).not.toContain('第 1 轮证据')
      expect(document.body.textContent).not.toContain('第 2 轮证据')
      expect(document.querySelector('[role="dialog"]')).toBeNull()
    })

    it('窄容器里的「查看证据」同样被阻断', async () => {
      const { wrapper, cachedCards } = await revokeWithDrawerOpen()
      for (const button of cachedCards) await button.trigger('click')
      await settle()
      expect(wrapper.getComponent(EvidenceDrawer).props('item')).toBeNull()
      expect(document.body.textContent).not.toContain('第 1 轮证据')
    })

    it('阻断按请求代次持续：新引用、读取中、失败、撤权前请求与撤权后分页都不解除，撤权后的完整刷新成功才恢复', async () => {
      const { wrapper, items, detailButtons, cachedDetails, state } = await revokeWithDrawerOpen()
      // 撤权时的请求序号是 1。
      const base = wrapper.props('state')
      const stillBlocked = async (state: EvidenceState) => {
        await wrapper.setProps({ state })
        await settle()
        expect(detailButtons()).toHaveLength(0)
        for (const button of cachedDetails) await button.trigger('click')
        await settle()
        expect(wrapper.getComponent(EvidenceDrawer).props('item')).toBeNull()
        expect(document.querySelector('[role="dialog"]')).toBeNull()
      }

      // 同一份旧列表重渲染（含读取失败后保留旧数据）。
      await stillBlocked({ ...base, phase: 'error', error: new QualityApiError(kind, status) })
      await stillBlocked({ ...base, items })
      // 撤权前发出的 loadMore 在撤权后返回：新数组、ready、无错误，但代次不晚于撤权。
      await stillBlocked({ ...base, items: [loadedItem(1), loadedItem(2), loadedItem(3)], appliedSeq: 1, appliedFull: false })
      // 撤权前发出的完整刷新同理。
      await stillBlocked({ ...base, items: [loadedItem(1), loadedItem(2)], appliedSeq: 1, appliedFull: true })
      // 撤权后才发起、但只是分页追加：不是完整历史刷新。
      await stillBlocked({ ...base, items: [loadedItem(1), loadedItem(2), loadedItem(4)], requestSeq: 2, appliedSeq: 2, appliedFull: false })
      // 撤权后的完整刷新尚在读取中。
      await stillBlocked({ ...base, phase: 'loading', items: [], requestSeq: 3, appliedSeq: 0, appliedFull: false })

      // 授权恢复后，撤权后发起并成功完成的完整历史刷新：恢复（对比读取仍被撤权时会再次阻断）。
      state.revoked = false
      await wrapper.setProps({
        state: { ...base, phase: 'ready', error: null, items: [loadedItem(1), loadedItem(2)], requestSeq: 4, appliedSeq: 4, appliedFull: true },
      })
      await settle()
      await detailButtons()[0]!.trigger('click')
      await settle()
      expect(wrapper.getComponent(EvidenceDrawer).props('item')).not.toBeNull()
      expect(document.body.textContent).toContain('第 1 轮证据')
    })
  })

  it('已加载列表为空：比较入口仍在，写明无可比历史，并给出现有的清除筛选与加载更多', async () => {
    const { wrapper } = await mountPanel({
      items: [],
      filters: { from: null, until: null, source: 'simulation' },
      hasMore: true,
    })
    await switchView(wrapper, '渠道对比')
    const entry = wrapper.get('[data-testid="comparison-no-scope"]')
    expect(wrapper.find('[data-testid="channel-comparison"]').exists()).toBe(true)
    expect(entry.text()).toContain('暂无可比历史')
    expect(entry.text()).toContain('不是全部历史')
    expect(entry.text()).toContain('还有未加载的证据')

    // 清除筛选沿用“当前没有证据”卡片里的现有按钮（另有筛选条一个），比较入口不再重复一个。
    expect(entry.findAll('button').some((button) => button.text() === '清除筛选')).toBe(false)
    const clears = wrapper.findAll('button').filter((button) => button.text() === '清除筛选')
    expect(clears).toHaveLength(2)
    await clears[1]!.trigger('click')
    expect(wrapper.emitted('clear')).toHaveLength(1)
    const more = entry.findAll('button').find((button) => button.text() === '加载更多证据')!
    await more.trigger('click')
    expect(wrapper.emitted('load-more')).toHaveLength(1)
  })

  it('有证据时常驻说明口径只来自已加载的证据', async () => {
    const { wrapper } = await mountPanel({ items: [loadedItem(1)], comparisonApi: revocableApi().api, hasMore: true })
    await switchView(wrapper, '渠道对比')
    const note = wrapper.get('[data-testid="scope-discovery-note"]')
    expect(note.text()).toContain('只从已加载的 1 条')
    expect(note.text()).toContain('还有未加载的证据')
  })
})
