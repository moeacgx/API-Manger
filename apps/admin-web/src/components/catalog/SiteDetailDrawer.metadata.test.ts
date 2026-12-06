import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import type { SiteDetail } from '@/api/catalog'
import SiteDetailDrawer from './SiteDetailDrawer.vue'

// 站点详情的三个编辑入口：每个入口只对应自己的对象，非管理员不显示。

afterEach(() => {
  document.body.innerHTML = ''
})

const detail: SiteDetail = {
  site: {
    id: 's1',
    name: 'DragonAPI',
    entry_url: 'https://example.com',
    collection_state: 'collected',
    authorization_state: 'unconfigured',
    group_count: 1,
  },
  groups: [
    {
      id: 'g1',
      name: 'Plus',
      description: '示例分组',
      category_key: 'codex',
      confirmed_tag_keys: [],
      suggested_tag_keys: [],
      version: 2,
      lines: [
        {
          id: 'l1',
          model_key: 'gpt-5',
          model_name: 'GPT-5',
          listed: true,
          quote: {
            state: 'comparable',
            nominal_multiplier: '2.00',
            effective_multiplier: '0.20',
            currency: 'CNY',
            billing_unit: '1M tokens',
            checked_at: '2026-12-01T08:00:00Z',
          },
        },
      ],
    },
  ],
  sources: [],
}

function mountDrawer(canEditMetadata: boolean) {
  return mount(SiteDetailDrawer, {
    props: {
      state: { phase: 'ready' as const, id: 's1', detail },
      tags: [],
      categories: ['codex'],
      canEditMetadata,
    },
    attachTo: document.body,
  })
}

function buttonByLabel(label: string): HTMLButtonElement | undefined {
  return document.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`) ?? undefined
}

describe('站点详情的资料编辑入口', () => {
  it('非管理员看不到站点、分组与线路的资料编辑入口', async () => {
    mountDrawer(false)
    await flushPromises()

    expect(document.querySelector('button[aria-label^="编辑站点资料"]')).toBeNull()
    expect(document.querySelector('button[aria-label^="编辑分组资料"]')).toBeNull()
    expect(document.querySelector('button[aria-label^="编辑线路资料"]')).toBeNull()
  })

  it('管理员看到分别对应本对象的三个入口', async () => {
    mountDrawer(true)
    await flushPromises()

    expect(buttonByLabel('编辑站点资料：DragonAPI')?.textContent).toContain('编辑站点资料')
    expect(buttonByLabel('编辑分组资料：Plus')?.textContent).toContain('编辑分组资料')
    // 可见文字按界面口径用「模型」；可访问名称仍与目录页共用「编辑线路资料」。
    expect(buttonByLabel('编辑线路资料：GPT-5')?.textContent).toContain('编辑模型资料')
  })

  it('点击入口发出对应对象的目标，不按名称猜 ID', async () => {
    const wrapper = mountDrawer(true)
    await flushPromises()

    buttonByLabel('编辑站点资料：DragonAPI')!.click()
    buttonByLabel('编辑分组资料：Plus')!.click()
    buttonByLabel('编辑线路资料：GPT-5')!.click()

    expect(wrapper.emitted('edit-metadata')).toEqual([
      [{ kind: 'site', id: 's1', name: 'DragonAPI' }],
      [{ kind: 'group', id: 'g1', name: 'Plus' }],
      [{ kind: 'line', id: 'l1', name: 'GPT-5' }],
    ])
  })
})
