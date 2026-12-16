import { KeepAlive, defineComponent, h, ref } from 'vue'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type {
  TrafficCursor,
  TrafficHistoryPage as TrafficHistoryPageDto,
  TrafficMetadata,
  TrafficObservation,
  TrafficState,
  TrafficTarget,
} from '@/api/traffic'
import TrafficHistoryPage from './TrafficHistoryPage.vue'

// DOM 回归：目标只来自服务端返回；相同标签的不同 scope 分别读取；
// 零量与缺失在过期记录里仍然分开；权限/空/停用/错误状态；停用与迟到响应；
// 真实组件渲染服务端 DTO，页面上没有任何写控件。

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

function metadata(): TrafficMetadata {
  return {
    generated_at: 1_764_691_200,
    reliable_from_ts: 1_764_687_600,
    data_start_ts: 1_764_684_000,
    data_end_ts: 1_764_691_200,
    last_flushed_at: 1_764_691_200,
    runtime_pending_batch_count: 0,
    runtime_flush_failure_count: 0,
    runtime_last_flush_error_at: 0,
    bucket_level: 'channel',
    bucket_seconds: 3600,
    retention_days: 14,
    partial: false,
    detail_available: true,
    uncovered_channel_types: [],
    invalid_sample_count: 0,
    dimension_overflow_count: 0,
    dropped_metric_event_count: 0,
    dropped_failure_event_count: 0,
    dimension_hash_collision_count: 0,
    backfill: null,
  }
}

function metrics(attempts: number) {
  return {
    attempts,
    attempt_eligible: attempts,
    successes: attempts,
    failures: 0,
    cancelled: 0,
    quality_eligible: attempts,
    quality_successes: attempts,
    upstream_calls: attempts,
    upstream_status_samples: attempts,
    upstream_429: 0,
    upstream_4xx: 0,
    upstream_5xx: 0,
    latency_samples: attempts,
    avg_latency_ms: attempts === 0 ? null : 420.5,
    p95_latency_ms: attempts === 0 ? null : 900,
    ttft_samples: attempts,
    avg_ttft_ms: attempts === 0 ? null : 120.25,
    p95_ttft_ms: attempts === 0 ? null : 300,
    live_events: attempts,
    legacy_events: 0,
    minimum_samples: 20,
    sample_sufficient: false,
  }
}

function observation(
  id: number,
  state: TrafficState,
  attempts: number | null,
  overrides: Partial<TrafficObservation> = {},
): TrafficObservation {
  return {
    id,
    window: { start: 1_764_684_000 + id * 10, end: 1_764_684_000 + id * 10 + 5 },
    generation: 2,
    source: 'newapi_live',
    source_commit: '16e54faa',
    requested_source: 'same_origin_read',
    received_at: 1_764_684_000 + id * 10 + 6,
    state,
    late: false,
    conflicting: false,
    complete: false,
    suitability: 'AggregateOnly',
    metrics: attempts === null ? null : metrics(attempts),
    metadata: metadata(),
    reasons: state === 'Stale' ? ['Stale', 'CoverageInsufficient'] : [],
    ...overrides,
  }
}

function page(
  items: TrafficObservation[],
  state: TrafficState = 'Observed',
  next: TrafficCursor | null = null,
): TrafficHistoryPageDto {
  return { items, next, state, complete: false, suitability: 'AggregateOnly' }
}

const cursor: TrafficCursor = {
  scope: 'scope-1',
  target: 'a',
  end: 1_764_684_020,
  start: 1_764_684_000,
  id: 2,
  ceiling: 40,
}

function target(key: string, overrides: Partial<TrafficTarget> = {}): TrafficTarget {
  return {
    target: key,
    instance: { id: '7', label: '主实例' },
    group: 'g-plus',
    requested_model: 'gpt-5',
    ...overrides,
  }
}

interface Handler {
  (url: string): Response | Promise<Response>
}

function stubFetch(handler: Handler) {
  const calls: { url: string; init: RequestInit }[] = []
  const spy = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    calls.push({ url, init: init ?? {} })
    return handler(url)
  })
  vi.stubGlobal('fetch', spy)
  return { spy, calls }
}

async function settle() {
  await flushPromises()
  await flushPromises()
}

afterEach(() => {
  vi.unstubAllGlobals()
  document.body.innerHTML = ''
})

describe('TrafficHistoryPage', () => {
  it('挂载只读取授权目标；选择后才读取该目标历史，不带游标也不带范围声明', async () => {
    const { calls } = stubFetch((url) => {
      if (url.includes('/traffic/targets/a/history')) {
        return json(page([observation(1, 'Observed', 12)]))
      }
      return json({ items: [target('a')], next: null })
    })
    const wrapper = mount(TrafficHistoryPage)
    await settle()

    expect(calls).toHaveLength(1)
    expect(calls[0]!.url).toBe('/api/v1/traffic/targets?limit=20')
    expect(calls[0]!.init.credentials).toBe('same-origin')
    expect(calls[0]!.init.cache).toBe('no-store')
    expect(wrapper.text()).toContain('先在上方选择一个已授权目标')
    expect(wrapper.find('[data-field="evidence"]').exists()).toBe(false)

    await wrapper.get('[data-target="a"]').trigger('click')
    await settle()

    expect(calls).toHaveLength(2)
    expect(calls[1]!.url).toBe('/api/v1/traffic/targets/a/history?limit=20')
    expect(calls[1]!.url).not.toContain('cursor')
    expect(wrapper.text()).not.toContain('请求失败')
    // 页面没有任何写控件。
    expect(wrapper.findAll('form')).toHaveLength(0)
    expect(wrapper.findAll('input, textarea, select')).toHaveLength(0)
    expect(wrapper.text()).toContain('首条窗口')
    expect(wrapper.text()).toContain('记录 ID 1 · 尝试 12')
    wrapper.unmount()
  })

  it('相同标签但不同 scope：按返回的 target 读取，游标原样回传，摘要不随续页变化', async () => {
    const shared = { instance: { id: '9', label: '同名实例' }, group: 'g', requested_model: 'm' }
    const { calls } = stubFetch((url) => {
      if (url.includes('/traffic/targets/bzz/history')) {
        if (url.includes('cursor=')) {
          return json(page([observation(7, 'Stale', 0)], 'Stale', null))
        }
        return json(page([observation(3, 'Observed', 5)], 'Observed', {
          ...cursor,
          target: 'bzz',
          id: 3,
        }))
      }
      return json({ items: [target('aaa', shared), target('bzz', shared)], next: null })
    })
    const wrapper = mount(TrafficHistoryPage)
    await settle()

    const buttons = wrapper.findAll('[data-target]')
    expect(buttons).toHaveLength(2)
    expect(buttons[0]!.text()).toContain('同名范围')
    await wrapper.get('[data-target="bzz"]').trigger('click')
    await settle()

    expect(wrapper.get('[data-target="bzz"]').attributes('aria-pressed')).toBe('true')
    expect(wrapper.get('[data-target="aaa"]').attributes('aria-pressed')).toBe('false')
    const historyCall = calls[1]!.url
    expect(historyCall.startsWith('/api/v1/traffic/targets/bzz/history?')).toBe(true)
    expect(wrapper.get('[data-state="summary"]').text()).toContain('已观测')

    await wrapper.get('[data-action="load-more"]').trigger('click')
    await settle()

    const moreCall = calls[2]!.url
    const params = new URL(moreCall, 'http://localhost').searchParams
    expect(params.get('cursor')).toBe(
      '{"scope":"scope-1","target":"bzz","end":1764684020,"start":1764684000,"id":3,"ceiling":40}',
    )
    expect(moreCall).toContain('cursor=%7B%22scope%22%3A%22scope-1%22')
    // 摘要仍是第一页；续页追加较早记录。
    expect(wrapper.get('[data-state="summary"]').text()).toContain('已观测')
    expect(wrapper.get('[data-state="summary"]').text()).not.toContain('已过期')
    expect(wrapper.findAll('[data-observation]').map((row) => row.attributes('data-observation'))).toEqual([
      '3',
      '7',
    ])
    wrapper.unmount()
  })

  it('过期记录里零量仍是 0，缺样本的延迟不补 0；空源站行不会显示成零流量', async () => {
    stubFetch((url) => {
      if (url.includes('/history')) {
        return json(
          page([
            observation(1, 'Stale', 0),
            observation(2, 'NoMatchingRow', null),
          ], 'Stale'),
        )
      }
      return json({ items: [target('a')], next: null })
    })
    const wrapper = mount(TrafficHistoryPage)
    await settle()
    await wrapper.get('[data-target="a"]').trigger('click')
    await settle()

    const stale = wrapper.get('[data-observation="1"]')
    expect(stale.get('[data-traffic-state="Stale"]').text()).toContain('已过期')
    expect(stale.get('[data-metric="attempts"]').text()).toBe('0')
    expect(stale.get('[data-metric="latency"]').text()).toContain('缺失（无样本）')
    expect(stale.get('[data-flag="reason"]').text()).toContain('已过期')

    const empty = wrapper.get('[data-observation="2"]')
    expect(empty.get('[data-traffic-state="NoMatchingRow"]').text()).toContain('空源站行')
    expect(empty.get('[data-metric="missing"]').text()).toContain('没有指标行')
    expect(empty.text()).toContain('不能当作零流量')
    expect(empty.find('[data-metric="attempts"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('迟到与冲突各自独立显示，不因 Observed 消失', async () => {
    stubFetch((url) => {
      if (url.includes('/history')) {
        return json(page([observation(1, 'Observed', 4, { late: true, conflicting: true })]))
      }
      return json({ items: [target('a')], next: null })
    })
    const wrapper = mount(TrafficHistoryPage)
    await settle()
    await wrapper.get('[data-target="a"]').trigger('click')
    await settle()

    const row = wrapper.get('[data-observation="1"]')
    expect(row.get('[data-flag="late"]').text()).toContain('迟到写入')
    expect(row.get('[data-flag="conflicting"]').text()).toContain('冲突观测')
    wrapper.unmount()
  })

  it('没有已授权目标：显示空状态，不发起历史请求', async () => {
    const { calls } = stubFetch(() => json({ items: [], next: null }))
    const wrapper = mount(TrafficHistoryPage)
    await settle()

    expect(wrapper.get('[data-state="no-targets"]').text()).toContain('没有可读取的目标')
    expect(calls).toHaveLength(1)
    wrapper.unmount()
  })

  it('目标 403：说明权限并清空；历史 403 清空已显示的记录并提供重新读取', async () => {
    const { calls } = stubFetch((url) => {
      if (url.includes('/history')) {
        return json({ error: { code: 'forbidden' } }, 403)
      }
      return json({ items: [target('a')], next: null })
    })
    const wrapper = mount(TrafficHistoryPage)
    await settle()
    await wrapper.get('[data-target="a"]').trigger('click')
    await settle()

    expect(wrapper.get('[data-state="history-error"]').text()).toContain('没有读取这个目标的权限')
    expect(wrapper.findAll('[data-observation]')).toHaveLength(0)
    expect(wrapper.find('[data-state="summary"]').exists()).toBe(false)

    await wrapper.get('[data-action="restore-scope"]').trigger('click')
    await settle()
    expect(calls.filter((call) => call.url.endsWith('/traffic/targets?limit=20'))).toHaveLength(2)
    wrapper.unmount()
  })

  it('流量历史关闭：显示明确状态，不提供无意义的重试', async () => {
    stubFetch((url) => {
      if (url.includes('/history')) {
        return json({ error: { code: 'traffic_history_disabled' } }, 503)
      }
      return json({ items: [target('a')], next: null })
    })
    const wrapper = mount(TrafficHistoryPage)
    await settle()
    await wrapper.get('[data-target="a"]').trigger('click')
    await settle()

    const error = wrapper.get('[data-state="history-error"]')
    expect(error.text()).toContain('流量历史已关闭')
    expect(error.findAll('button')).toHaveLength(0)
    wrapper.unmount()
  })

  it('KeepAlive 停用：中止读取并给出提示；迟到的响应不写入；重新激活不自动读取', async () => {
    let respondHistory!: (response: Response) => void
    const historyFirst = new Promise<Response>((resolve) => {
      respondHistory = resolve
    })
    const { calls } = stubFetch((url) => {
      if (url.includes('/history')) return historyFirst
      return json({ items: [target('a')], next: null })
    })

    const Host = defineComponent({
      setup() {
        const show = ref(true)
        return { show }
      },
      render() {
        return h(KeepAlive, null, this.show ? [h(TrafficHistoryPage)] : [])
      },
    })
    const wrapper = mount(Host)
    await settle()
    await wrapper.get('[data-target="a"]').trigger('click')
    await settle()
    expect(calls).toHaveLength(2)

    // 页面被停用（切换到其它标签）后，迟到的历史响应不得写入。
    const host = wrapper.vm as unknown as { show: boolean }
    host.show = false
    await settle()
    respondHistory(
      new Response(JSON.stringify(page([observation(1, 'Observed', 9)])), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    )
    await settle()

    host.show = true
    await settle()
    expect(wrapper.find('[data-observation]').exists()).toBe(false)
    expect(wrapper.get('[data-state="paused"]').text()).toContain('不会自动刷新')
    expect(calls.filter((call) => call.url.includes('/history'))).toHaveLength(1)
    wrapper.unmount()
  })

  describe('后端 422 invalid_query 的续页', () => {
    const invalidQuery = () => json({ error: { code: 'invalid_query' } }, 422)

    it('目标续页被拒绝：清空目标与历史，诚实说明分页位置不可用；只有显式重新读取才发不带游标的新请求', async () => {
      let targetCalls = 0
      const { calls } = stubFetch((url) => {
        if (url.includes('/history')) return json(page([observation(1, 'Observed', 3)]))
        if (url.includes('cursor=')) return invalidQuery()
        targetCalls += 1
        return targetCalls === 1
          ? json({ items: [target('a')], next: { after: 'a' } })
          : json({ items: [target('c')], next: null })
      })
      const wrapper = mount(TrafficHistoryPage)
      await settle()
      await wrapper.get('[data-target="a"]').trigger('click')
      await settle()
      expect(wrapper.findAll('[data-observation]')).toHaveLength(1)

      await wrapper.get('[data-action="load-more-targets"]').trigger('click')
      await settle()

      expect(calls.at(-1)!.url).toBe('/api/v1/traffic/targets?limit=20&cursor=%7B%22after%22%3A%22a%22%7D')
      expect(wrapper.findAll('[data-target]')).toHaveLength(0)
      expect(wrapper.findAll('[data-observation]')).toHaveLength(0)
      expect(wrapper.find('[data-state="summary"]').exists()).toBe(false)
      const text = wrapper.text()
      expect(text).toContain('分页位置不可用')
      expect(text).toContain('不能据此判断授权已被撤销')
      expect(text).not.toContain('请求失败')
      // 不自动恢复。
      const before = calls.length
      await settle()
      expect(calls).toHaveLength(before)

      await wrapper.get('[data-action="reread-targets"]').trigger('click')
      await settle()
      expect(calls.at(-1)!.url).toBe('/api/v1/traffic/targets?limit=20')
      expect(wrapper.findAll('[data-target]').map((button) => button.attributes('data-target'))).toEqual(['c'])
      expect(wrapper.find('[data-state="no-selection"]').exists()).toBe(true)
      wrapper.unmount()
    })

    it('历史续页被拒绝：清掉该目标的旧记录与摘要，保留目标列表，提供从第一页重新读取（不带旧游标）', async () => {
      let historyCalls = 0
      const { calls } = stubFetch((url) => {
        if (url.includes('/history')) {
          historyCalls += 1
          if (historyCalls === 1) {
            return json(page([observation(1, 'Observed', 3)], 'Observed', cursor))
          }
          return url.includes('cursor=')
            ? invalidQuery()
            : json(page([observation(8, 'Observed', 6)], 'Observed', null))
        }
        return json({ items: [target('a'), target('b')], next: null })
      })
      const wrapper = mount(TrafficHistoryPage)
      await settle()
      await wrapper.get('[data-target="a"]').trigger('click')
      await settle()
      await wrapper.get('[data-action="load-more"]').trigger('click')
      await settle()

      expect(calls.at(-1)!.url).toContain('cursor=%7B%22scope%22')
      expect(wrapper.findAll('[data-observation]')).toHaveLength(0)
      expect(wrapper.find('[data-state="summary"]').exists()).toBe(false)
      expect(wrapper.find('[data-action="load-more"]').exists()).toBe(false)
      expect(wrapper.get('[data-state="history-error"]').text()).toContain('分页位置不可用')
      expect(wrapper.get('[data-state="history-error"]').text()).toContain('不能据此判断授权已被撤销')
      // 目标列表保持不变，没有被清掉或重新读取。
      expect(wrapper.findAll('[data-target]')).toHaveLength(2)
      expect(wrapper.get('[data-target="a"]').attributes('aria-pressed')).toBe('true')
      expect(calls.filter((call) => call.url.includes('/traffic/targets?'))).toHaveLength(1)

      await wrapper.get('[data-action="reread-first-page"]').trigger('click')
      await settle()
      expect(calls.at(-1)!.url).toBe('/api/v1/traffic/targets/a/history?limit=20')
      expect(wrapper.findAll('[data-observation]').map((row) => row.attributes('data-observation'))).toEqual(['8'])
      expect(wrapper.find('[data-state="history-error"]').exists()).toBe(false)
      wrapper.unmount()
    })

    it('瞬时 503 的续页失败不清数据：保留记录与游标，再点一次用同一个游标重试', async () => {
      let moreCalls = 0
      const { calls } = stubFetch((url) => {
        if (url.includes('/history')) {
          if (!url.includes('cursor=')) {
            return json(page([observation(1, 'Observed', 3)], 'Observed', cursor))
          }
          moreCalls += 1
          return moreCalls === 1
            ? json({ error: { code: 'traffic_history_unavailable' } }, 503)
            : json(page([observation(2, 'Observed', 4)], 'Observed', null))
        }
        return json({ items: [target('a')], next: null })
      })
      const wrapper = mount(TrafficHistoryPage)
      await settle()
      await wrapper.get('[data-target="a"]').trigger('click')
      await settle()
      await wrapper.get('[data-action="load-more"]').trigger('click')
      await settle()

      expect(wrapper.get('[data-state="more-error"]').text()).toContain('流量历史暂时不可用')
      expect(wrapper.find('[data-state="history-error"]').exists()).toBe(false)
      expect(wrapper.findAll('[data-observation]')).toHaveLength(1)
      expect(wrapper.find('[data-state="summary"]').exists()).toBe(true)

      await wrapper.get('[data-action="load-more"]').trigger('click')
      await settle()
      const retried = calls.filter((call) => call.url.includes('cursor='))
      expect(retried).toHaveLength(2)
      expect(retried[1]!.url).toBe(retried[0]!.url)
      expect(wrapper.findAll('[data-observation]').map((row) => row.attributes('data-observation'))).toEqual([
        '1',
        '2',
      ])
      wrapper.unmount()
    })
  })

  it('主从布局：目标列表只在左侧读取；选择后才在右侧渲染所选目标的当前详情', async () => {
    const { calls } = stubFetch((url) => {
      if (url.includes('/history')) return json(page([observation(1, 'Observed', 3)]))
      return json({ items: [target('a'), target('b')], next: null })
    })
    const wrapper = mount(TrafficHistoryPage)
    await settle()

    const master = wrapper.get('[data-testid="traffic-master"]')
    expect(master.findAll('[data-target]')).toHaveLength(2)
    expect(master.get('[data-testid="traffic-target-count"]').text()).toContain('已读取 2 个授权目标')

    const detail = wrapper.get('[data-testid="traffic-detail"]')
    expect(detail.find('[data-state="no-selection"]').exists()).toBe(true)
    expect(detail.find('[data-testid="traffic-current"]').exists()).toBe(false)
    expect(calls).toHaveLength(1)

    await wrapper.get('[data-target="b"]').trigger('click')
    await settle()

    // 目标列表不重读、不预取另一个目标；右侧只展示被选中的目标。
    expect(master.findAll('[data-target]')).toHaveLength(2)
    expect(calls.filter((call) => call.url.includes('/traffic/targets?'))).toHaveLength(1)
    expect(calls.filter((call) => call.url.includes('/history'))).toHaveLength(1)
    expect(calls.filter((call) => call.url.includes('/history'))[0]!.url).toBe(
      '/api/v1/traffic/targets/b/history?limit=20',
    )
    const current = detail.get('[data-testid="traffic-current"]')
    expect(current.get('[data-field="target-instance"]').text()).toBe('主实例')
    expect(current.get('[data-field="target-group"]').text()).toBe('g-plus')
    expect(current.get('[data-field="target-model"]').text()).toBe('gpt-5')
    expect(current.get('[data-field="target-key"]').text()).toBe('b')
    expect(detail.find('[data-state="summary"]').exists()).toBe(true)
    expect(detail.findAll('[data-observation]')).toHaveLength(1)
    wrapper.unmount()
  })

  it('帮助入口只切换本地说明：点开与收起都不发起额外请求', async () => {
    const { calls } = stubFetch(() => json({ items: [target('a')], next: null }))
    const wrapper = mount(TrafficHistoryPage)
    await settle()
    expect(calls).toHaveLength(1)

    const help = wrapper.get('button[aria-label="证据口径与边界：说明"]')
    expect(help.attributes('aria-expanded')).toBe('false')

    await help.trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(help.attributes('aria-expanded')).toBe('true')
    expect(document.body.querySelector('[role="dialog"]')!.textContent).toContain('AggregateOnly')

    await help.trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(help.attributes('aria-expanded')).toBe('false')
    expect(document.body.querySelector('[role="dialog"]')).toBeNull()

    // 读接口次数不变：帮助只动本地开关状态。
    expect(calls).toHaveLength(1)
    wrapper.unmount()
  })
})
