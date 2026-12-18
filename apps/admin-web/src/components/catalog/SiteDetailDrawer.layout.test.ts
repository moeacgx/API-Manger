import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { GroupInfo, SiteDetail } from '@/api/catalog'
import type { DiscoverySource, SourceField, SourceHistoryItem } from '@/api/sources'
import { useSources, type SourcesApi } from '@/composables/useSources'
import SiteDetailDrawer from './SiteDetailDrawer.vue'

// 抽屉层级：分组模型在前，分类与设置与来源细节收进可按需打开的区域；
// 上游参考价只读已有来源快照，标成站点公开参考，不归入分组。

const authorizedSource: DiscoverySource = {
  id: 'approved_origin',
  kind: 'original_new_api',
  enabled: true,
  permission_configured: true,
  acquisition: 'server_fetch',
  refresh_available: true,
  icon_available: false,
}

function field(value: unknown, state = 'reported'): SourceField {
  return { state, value, source_url: 'https://origin.example/pricing', captured_at: '2026-12-05T08:00:00Z' }
}

function historyItem(models: unknown[], over: Partial<SourceHistoryItem> = {}): SourceHistoryItem {
  return {
    source_id: 'discovery:approved_origin',
    stable_id: 'st1',
    snapshot_id: 'n1',
    url: 'https://origin.example/pricing',
    captured_at: '2026-12-05T08:00:00Z',
    review_required: false,
    raw_snapshot: {
      claimed_entry_url: null,
      projection: 'catalog.source.v1',
      fields: { declared_models: field(models) },
    },
    ...over,
  }
}

function group(over: Partial<GroupInfo> = {}): GroupInfo {
  return {
    id: 'g1',
    name: 'Pro 号池',
    description: '文本对话与复用缓存。',
    category_key: 'codex',
    confirmed_tag_keys: ['m2_fixture'],
    suggested_tag_keys: [],
    version: 3,
    lines: [
      {
        id: 'l1',
        model_key: 'gemini-pro',
        model_name: 'Gemini Pro',
        listed: true,
        quote: {
          state: 'comparable',
          nominal_multiplier: '2.00',
          effective_multiplier: '0.128',
          currency: 'CNY',
          billing_unit: '1M tokens',
          checked_at: '2026-12-05T08:00:00Z',
        },
      },
    ],
    ...over,
  }
}

function detail(groups: GroupInfo[] = [group()]): SiteDetail {
  return {
    site: {
      id: 's1',
      name: 'Cedar API',
      entry_url: 'https://cedar.example',
      collection_state: 'collected',
      authorization_state: 'authorized',
      group_count: groups.length,
    },
    groups,
    sources: [],
  }
}

const tags = [{ key: 'm2_fixture', name: 'Pro 号池标签', category_key: 'codex', active: true }]

async function setUp(options: {
  groups?: GroupInfo[]
  items?: SourceHistoryItem[]
  sources?: DiscoverySource[]
  withSources?: boolean
} = {}) {
  const api = {
    fetchDiscoverySources: vi.fn().mockResolvedValue({ providers: [], sources: options.sources ?? [authorizedSource] }),
    fetchReceipts: vi.fn().mockResolvedValue({ latest: null, last_success: null }),
    refreshSource: vi.fn(),
    fetchFetchOperation: vi.fn(),
    fetchSiteSources: vi.fn().mockResolvedValue({
      items: options.items ?? [],
      total: options.items?.length ?? 0,
      limit: 10,
      cursor: null,
      watermark: 1,
    }),
  }
  const sources = useSources({ api: api as unknown as SourcesApi, autoLoad: false })
  await sources.loadCapabilities()
  await sources.loadHistory('s1')

  const wrapper = mount(SiteDetailDrawer, {
    props: {
      state: { phase: 'ready' as const, id: 's1', detail: detail(options.groups) },
      tags,
      categories: ['codex'],
      canWriteTaxonomy: true,
      canEditMetadata: true,
      // 用 undefined 表示不传，等价于没有来源能力时隐藏来源相关区域。
      ...(options.withSources === false ? {} : { sources }),
    },
    attachTo: document.body,
  })
  await flushPromises()
  return { wrapper, api, sources }
}

function byText(text: string): HTMLButtonElement | undefined {
  return Array.from(document.body.querySelectorAll('button')).find((entry) =>
    entry.textContent?.includes(text),
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('站点抽屉：分组卡片层级', () => {
  it('组名、标签与模型在最前，分类与设置默认收起', async () => {
    const { wrapper } = await setUp()
    const text = document.body.textContent ?? ''

    expect(text).toContain('Pro 号池')
    expect(text).toContain('Pro 号池标签')
    expect(text).toContain('Gemini Pro')
    expect(text).toContain('0.128×')

    const settings = byText('分类与设置')!
    expect(settings.getAttribute('aria-expanded')).toBe('false')
    // 收起时只给一行摘要，不铺开完整建议与理由。
    expect(text).toContain('已确认 1')
    expect((document.getElementById('group-settings-g1') as HTMLElement).style.display).toBe('none')

    settings.click()
    await flushPromises()
    expect(settings.getAttribute('aria-expanded')).toBe('true')
    expect(document.querySelector('[data-confirmed-tags]')).not.toBeNull()
    expect((document.getElementById('group-settings-g1') as HTMLElement).style.display).toBe('')
    wrapper.unmount()
  })

  it('分类冲突用简明提醒保留在卡片里，并指向「分类与设置」', async () => {
    const conflicting = group({
      suggested_tag_keys: [
        {
          key: 'codex_pro',
          verdict: 'match',
          confidence: 91,
          reason: '模型列表包含 pro',
          evidence: '{"group_name":"Pro 号池"}',
          created_at: '2026-12-05T08:00:00Z',
        },
      ],
    })
    const { wrapper } = await setUp({ groups: [conflicting] })
    const alert = document.querySelector('[data-classification-conflict]')

    expect(alert?.textContent).toContain('最新建议与确认值不同')
    expect(alert?.textContent).toContain('建议新增 标签名称暂不可用')
    expect(alert?.textContent).toContain('确认独有 Pro 号池标签')
    expect(alert?.textContent).not.toContain('codex_pro')
    expect(alert?.textContent).toContain('分类与设置')
    wrapper.unmount()
  })

  it('没有冲突时不给解释性提醒', async () => {
    const { wrapper } = await setUp()
    expect(document.querySelector('[data-classification-conflict]')).toBeNull()
    wrapper.unmount()
  })

  it('站点抽屉保留分组，移除原始字段和导入回执', async () => {
    const { wrapper } = await setUp()
    expect(document.body.textContent).toContain('Pro 号池')
    expect(byText('站点资料与来源')).toBeUndefined()
    expect(document.querySelector('#site-details')).toBeNull()
    expect(document.body.textContent).not.toContain('原始字段')
    expect(document.body.textContent).not.toContain('来源与回执')
    wrapper.unmount()
  })

  it('打开分类编辑器时「分类与设置」保持展开，操作不会落进收起的区域', async () => {
    const { wrapper } = await setUp()
    const settings = byText('分类与设置')!
    expect(settings.getAttribute('aria-expanded')).toBe('false')

    // 收起状态下没有编辑器入口；展开后打开编辑器，摘要行仍保持展开。
    settings.click()
    await flushPromises()
    byText('确认 / 修订分类')!.click()
    await flushPromises()
    settings.click()
    await flushPromises()
    expect(byText('分类与设置')!.getAttribute('aria-expanded')).toBe('true')
    expect(document.querySelector('form[aria-label="分组分类编辑"]')).not.toBeNull()
    wrapper.unmount()
  })
})

describe('站点抽屉：上游参考价', () => {
  it('有明确金额时给出入口，默认收起；展开后标明是站点公开参考、来源与快照时间', async () => {
    const { wrapper } = await setUp({
      items: [
        historyItem([{ name: 'Gemini Pro', price: '1.28', currency: 'CNY', billing_unit: '百万输入 Token' }]),
      ],
    })

    const toggle = byText('查看参考价')!
    expect(toggle.textContent).toContain('查看参考价（1）')
    expect(toggle.getAttribute('aria-expanded')).toBe('false')

    toggle.click()
    await flushPromises()

    const text = document.body.textContent ?? ''
    expect(text).toContain('Gemini Pro')
    expect(text).toContain('1.28')
    expect(text).toContain('CNY')
    expect(text).toContain('百万输入 Token')
    expect(text).toContain('approved_origin')
    // 只能当站点公开参考：明确说不归入分组。
    expect(text).toContain('站点公开参考')
    expect(text).toContain('不归入具体分组')
    wrapper.unmount()
  })

  it('未记录金额时隐藏参考价区块', async () => {
    const { wrapper } = await setUp({ items: [historyItem([{ name: 'Gemini Pro', price: null }])] })

    expect(byText('查看参考价')).toBeUndefined()
    expect(document.querySelector('[data-upstream-price]')).toBeNull()
    expect(document.body.textContent).not.toContain('1.28')
    wrapper.unmount()
  })

  it('来源记录属于另一个站点时不显示其价格', async () => {
    const { wrapper, sources } = await setUp({
      items: [
        historyItem([{ name: 'Gemini Pro', price: '1.28', currency: 'CNY', billing_unit: '百万输入 Token' }]),
      ],
    })
    expect(document.querySelector('[data-upstream-price]')).not.toBeNull()

    await sources.loadHistory('other-site')
    await flushPromises()

    expect(document.querySelector('[data-upstream-price]')).toBeNull()
    wrapper.unmount()
  })

  it('许可未登记的来源不入价，也不把别的来源价格顶上来', async () => {
    const { wrapper } = await setUp({
      sources: [{ ...authorizedSource, permission_configured: false }],
      items: [
        historyItem([{ name: 'Gemini Pro', price: '1.28', currency: 'CNY', billing_unit: '百万输入 Token' }]),
      ],
    })

    expect(byText('查看参考价')).toBeUndefined()
    // 原始来源快照仍会照实展示（那是原有记录），但参考价区域不取这条价。
    expect(document.querySelector('[data-upstream-price]')?.textContent ?? '').not.toContain('1.28')
    wrapper.unmount()
  })

  it('待核对的快照不入价', async () => {
    const { wrapper } = await setUp({
      items: [
        historyItem(
          [{ name: 'Gemini Pro', price: '1.28', currency: 'CNY', billing_unit: '百万输入 Token' }],
          { review_required: true },
        ),
      ],
    })

    expect(byText('查看参考价')).toBeUndefined()
    expect(document.querySelector('[data-upstream-price]')).toBeNull()
    wrapper.unmount()
  })

  it('没有来源能力时不显示上游参考价区域', async () => {
    const { wrapper } = await setUp({ withSources: false })
    expect(byText('上游参考价')).toBeUndefined()
    wrapper.unmount()
  })
})
