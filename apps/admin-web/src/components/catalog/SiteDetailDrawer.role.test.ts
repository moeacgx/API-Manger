import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { SiteDetail } from '@/api/catalog'
import SiteDetailDrawer from './SiteDetailDrawer.vue'

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
}

function makeDetail(groupVersion: number): SiteDetail {
  return {
    site: {
      id: 's1',
      name: '隔离验收站',
      entry_url: 'https://m2-fixture.example.test',
      collection_state: 'collected',
      authorization_state: 'authorized',
      group_count: 1,
    },
    groups: [
      {
        id: 'g1',
        name: '同一上游分组',
        description: '',
        category_key: 'codex',
        confirmed_tag_keys: ['m2_fixture'],
        suggested_tag_keys: [],
        version: groupVersion,
        lines: [],
      },
    ],
    sources: [],
  }
}

const detail = makeDetail(3)

const tags = [{ key: 'm2_fixture', name: '隔离标签', category_key: 'codex', active: true }]

function previewBody(groupVersion = 3) {
  return {
    preview: {
      context_digest: 'd',
      contract: 'c',
      instructions: [{ kind: 'tag', key: 'm2_fixture', rule_version: 2, text: '已填充模板：同一上游分组' }],
      data: {
        schema: 'catalog.taxonomy.v1',
        site_id: 's1',
        site_version: 1,
        group_id: 'g1',
        group_version: groupVersion,
        group_name: '同一上游分组',
        group_description: '',
        confirmed_category_key: 'codex',
        confirmed_tag_keys: ['m2_fixture'],
        models: [],
        external_evidence_ids: [],
        evidence: [],
        policy: { version: 5, template: 't', rules: [] },
      },
      issued_at: '2026-12-04T00:00:00Z',
      expires_at: '2026-12-04T00:15:00Z',
    },
    provider: 'deterministic_fixture',
    measured: false,
  }
}

function mountDrawer(canWriteTaxonomy: boolean) {
  return mount(SiteDetailDrawer, {
    props: {
      state: { phase: 'ready', id: 's1', detail },
      tags,
      categories: ['codex'],
      policyVersion: 5,
      canWriteTaxonomy,
    },
    attachTo: document.body,
  })
}

function byText(text: string): HTMLButtonElement | undefined {
  return Array.from(document.body.querySelectorAll('button')).find((entry) =>
    entry.textContent?.includes(text),
  )
}

function byLabel(label: string): HTMLButtonElement | undefined {
  return Array.from(document.body.querySelectorAll('button')).find(
    (entry) => entry.getAttribute('aria-label') === label,
  )
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function previewCalls(calls: string[]): string[] {
  return calls.filter((url) => url.includes('/taxonomy/preview'))
}

afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('站点抽屉角色：分类写入口与只读摘要', () => {
  it('读角色只看到只读确认摘要，看不到确认/修订、显式分析或预览按钮', async () => {
    mountDrawer(false)
    await flushPromises()
    const text = document.body.textContent ?? ''
    expect(text).toContain('Codex')
    expect(text).not.toContain('codex')
    expect(text).toContain('隔离标签')
    expect(byText('确认 / 修订分类')).toBeUndefined()
    expect(byText('分类分析（离线夹具）')).toBeUndefined()
    expect(byLabel('预览分类变量：同一上游分组')).toBeUndefined()
  })

  it('管理员看到写入口，预览点击后只发同源 GET 并显示版本、规则文字与“仅预览、不是实测”', async () => {
    const calls: string[] = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        calls.push(String(input))
        return json(previewBody())
      }),
    )
    const wrapper = mountDrawer(true)
    await flushPromises()
    expect(byText('确认 / 修订分类')).toBeDefined()
    expect(byText('分类分析（离线夹具）')).toBeDefined()
    byLabel('预览分类变量：同一上游分组')!.click()
    await flushPromises()
    expect(calls.filter((url) => url.includes('/taxonomy/preview'))).toHaveLength(1)
    expect(calls.some((url) => url.includes('/taxonomy/analyses'))).toBe(false)
    const text = document.body.textContent ?? ''
    expect(text).toContain('分类变量预览')
    expect(text).toContain('分组版本 v3')
    expect(text).toContain('政策 v5')
    expect(text).toContain('m2_fixture')
    expect(text).toContain('已填充模板：同一上游分组')
    expect(text).toContain('仅预览、不是实测')
    wrapper.unmount()
  })

  it('角色丢失后收起预览与写入口，只读摘要保留', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => json(previewBody())))
    const wrapper = mountDrawer(true)
    await flushPromises()
    byLabel('预览分类变量：同一上游分组')!.click()
    await flushPromises()
    expect(document.body.textContent).toContain('分类变量预览')
    await wrapper.setProps({ canWriteTaxonomy: false })
    await flushPromises()
    expect(document.body.textContent).not.toContain('分类变量预览')
    expect(byText('确认 / 修订分类')).toBeUndefined()
    expect(document.body.textContent).toContain('隔离标签')
    wrapper.unmount()
  })

  it('同站点刷新只改分组版本时收起已显示预览且不自动重发，同版本刷新保留，点击新版本可重新展示', async () => {
    const calls: string[] = []
    let currentVersion = 3
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        calls.push(String(input))
        return json(previewBody(currentVersion))
      }),
    )
    const wrapper = mountDrawer(true)
    await flushPromises()
    byLabel('预览分类变量：同一上游分组')!.click()
    await flushPromises()
    expect(document.body.textContent).toContain('分组版本 v3')
    expect(previewCalls(calls)).toHaveLength(1)

    // 同版本的同范围刷新：保留已显示预览，也不发新请求。
    await wrapper.setProps({ state: { phase: 'ready', id: 's1', detail: makeDetail(3) } })
    await flushPromises()
    expect(document.body.textContent).toContain('分组版本 v3')
    expect(previewCalls(calls)).toHaveLength(1)

    // 仅分组版本变化：收起，且不自动重发。
    await wrapper.setProps({ state: { phase: 'ready', id: 's1', detail: makeDetail(4) } })
    await flushPromises()
    expect(document.body.textContent).not.toContain('分类变量预览')
    expect(previewCalls(calls)).toHaveLength(1)

    // 手动点击当前版本：重新读取并显示新版本。
    currentVersion = 4
    byLabel('预览分类变量：同一上游分组')!.click()
    await flushPromises()
    expect(document.body.textContent).toContain('分类变量预览')
    expect(document.body.textContent).toContain('分组版本 v4')
    expect(previewCalls(calls)).toHaveLength(2)

    // 分组被移除：同样收起。
    await wrapper.setProps({ state: { phase: 'ready', id: 's1', detail: { ...makeDetail(4), groups: [] } } })
    await flushPromises()
    expect(document.body.textContent).not.toContain('分类变量预览')
    wrapper.unmount()
  })

  it('在途旧请求遇到分组版本变化后即使成功也不显示，重新点击当前版本才展示', async () => {
    const calls: string[] = []
    const pending = deferred<Response>()
    vi.stubGlobal(
      'fetch',
      vi.fn((input: RequestInfo | URL) => {
        calls.push(String(input))
        return pending.promise
      }),
    )
    const wrapper = mountDrawer(true)
    await flushPromises()
    byLabel('预览分类变量：同一上游分组')!.click()
    await flushPromises()
    expect(document.body.textContent).toContain('正在读取分类预览')

    await wrapper.setProps({ state: { phase: 'ready', id: 's1', detail: makeDetail(4) } })
    await flushPromises()
    expect(document.body.textContent).not.toContain('分类变量预览')
    expect(previewCalls(calls)).toHaveLength(1)

    // 旧请求后来成功，也不能重新渲染。
    pending.resolve(json(previewBody(3)))
    await flushPromises()
    expect(document.body.textContent).not.toContain('分类变量预览')
    expect(document.body.textContent).not.toContain('分组版本 v3')

    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        calls.push(String(input))
        return json(previewBody(4))
      }),
    )
    byLabel('预览分类变量：同一上游分组')!.click()
    await flushPromises()
    expect(document.body.textContent).toContain('分组版本 v4')
    expect(previewCalls(calls)).toHaveLength(2)
    wrapper.unmount()
  })
})
