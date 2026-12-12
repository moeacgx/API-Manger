import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import { QualityApiError } from '@/api/quality'
import type { ComparisonApi, ComparisonBase, ComparisonDrillRequest } from '@/api/quality-comparison'
import {
  baseQuery,
  buildResponse,
  cedarScenario,
  loadedItem,
  type FixtureOptions,
  type RoundSpec,
} from '@/api/quality-comparison-fixtures'
import ChannelComparisonPanel from './ChannelComparisonPanel.vue'

// 渠道质量对比：排行 → 日期 → 精确分组与逐轮证据。数字全部来自服务端汇总（这里用合同替身），
// 界面只显示，不回算。

type Fetch = ComparisonApi['fetchChannelComparison']

const NOW = () => new Date('2026-12-06T06:00:00Z')

function api(
  rounds: RoundSpec[] = cedarScenario(),
  options: FixtureOptions & { limit?: number } = {},
) {
  return vi.fn<Fetch>(async (_key, base: ComparisonBase, drill: ComparisonDrillRequest) =>
    buildResponse(rounds, base, options.limit ? { ...drill, limit: options.limit } : drill, options),
  )
}

async function mountPanel(
  fetch: ReturnType<typeof api>,
  props: Record<string, unknown> = {},
) {
  const wrapper = mount(ChannelComparisonPanel, {
    props: {
      planKey: 'p1',
      planVersion: 2,
      items: [loadedItem(1), loadedItem(2)],
      api: { fetchChannelComparison: fetch },
      now: NOW,
      ...props,
    },
    attachTo: document.body,
  })
  await flushPromises()
  return wrapper
}

type Wrapper = Awaited<ReturnType<typeof mountPanel>>

function rankedRows(wrapper: Wrapper) {
  return wrapper.findAll('[data-testid="ranked-list"] li')
}

async function pickChannel(wrapper: Wrapper, id: string) {
  await wrapper.find(`[data-testid="comparison-ranking"] [data-channel="${id}"]`).trigger('click')
  await flushPromises()
}

async function pickDate(wrapper: Wrapper, date: string) {
  await wrapper.find(`[data-table-day="${date}"]`).trigger('click')
  await flushPromises()
}

describe('渠道质量对比：区间排行', () => {
  it('按服务端顺序排行；显示分子分母、证据不足单列；低样本与未知归属另列且不参加排行', async () => {
    const wrapper = await mountPanel(api())
    const rows = rankedRows(wrapper)
    expect(rows.map((row) => row.find('[data-channel]').attributes('data-channel'))).toEqual(['cedar', 'riverline'])
    // 通过率低的在前：Cedar 16/22，Riverline 11/12。
    expect(rows[0]!.text()).toContain('72.7%')
    expect(rows[0]!.text()).toContain('16/22 轮通过')
    expect(rows[0]!.text()).toContain('1 轮证据不足')
    expect(rows[1]!.text()).toContain('91.7%')
    expect(rows[1]!.text()).toContain('11/12 轮通过')

    const weak = wrapper.findAll('[data-testid="unranked-list"] li')
    expect(weak).toHaveLength(2)
    expect(weak[0]!.text()).toContain('雾岛 API')
    expect(weak[0]!.text()).toContain('样本少：完成 1 轮，不足 10 轮')
    expect(weak[1]!.text()).toContain('未知归属')
    expect(weak[1]!.text()).toContain('不参加排行')
    expect(weak[1]!.text()).toContain('不按名称猜测')
    wrapper.unmount()
  })

  it('显示窗口、时区、来源、分母与覆盖：纳入/候选、已排除原因、读取时间', async () => {
    const wrapper = await mountPanel(api(cedarScenario(), { excluded: { other_version: 2, other_source: 3 } }))
    expect(wrapper.find('[data-testid="scope-window"]').text()).toContain('11-30–12-06（共 7 天）')
    expect(wrapper.find('[data-testid="scope-window"]').text()).toContain('UTC+08:00')
    expect(wrapper.find('[data-testid="scope-source"]').text()).toContain('正式授权实测')
    const coverage = wrapper.find('[data-testid="scope-coverage"]').text()
    expect(coverage).toMatch(/纳入 37 \/ 候选 42 轮/)
    expect(coverage).toContain('其他版本口径 2')
    expect(coverage).toContain('其他证据来源 3')
    expect(wrapper.find('[data-testid="other-version-note"]').text()).toContain('2 轮因版本口径与所选不同')
    const details = wrapper.find('[data-testid="comparison-details"]').text()
    expect(details).toContain('gpt-5.2-sol')
    expect(details).toContain('exec-1')
    expect(details).toContain('fixed-v1')
    expect(details).toContain('map-1')
    wrapper.unmount()
  })

  it('切换指标：P95 与尝试量各用服务端的排行和值；P95 不由界面平均或重算', async () => {
    const fetch = api()
    const wrapper = await mountPanel(fetch)
    await wrapper.find('[data-metric="p95_latency_ms"]').trigger('click')
    const latency = rankedRows(wrapper)
    expect(latency.map((row) => row.find('[data-channel]').attributes('data-channel'))).toEqual(['cedar', 'riverline'])
    expect(latency[0]!.find('[data-testid="rank-value"]').text()).toMatch(/^\d[\d,]* ms$/)
    expect(latency[0]!.text()).toContain('32 个有计时的成功样本')
    // 雾岛只有 1 个计时样本：显示值但标低样本，不参加排行。
    expect(wrapper.find('[data-testid="unranked-list"]').text()).toContain('样本少：1 个计时样本，不足 20 个')

    await wrapper.find('[data-metric="attempted_samples"]').trigger('click')
    const volume = rankedRows(wrapper)
    expect(volume.map((row) => row.find('[data-channel]').attributes('data-channel'))).toEqual(['cedar', 'riverline', 'mist'])
    expect(volume[0]!.find('[data-testid="rank-value"]').text()).toBe('45 次')
    // 切换指标不需要再读后端。
    expect(fetch).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-metric="attempted_samples"]').attributes('aria-pressed')).toBe('true')
    wrapper.unmount()
  })

  it('没有任何记录的窗口：说明缺测，不画 0%', async () => {
    const wrapper = await mountPanel(api([]))
    expect(wrapper.find('[data-testid="comparison-empty"]').text()).toContain('该范围暂无可比证据')
    expect(wrapper.find('[data-testid="comparison-empty"]').text()).toContain('不等于通过，也不是 0%')
    expect(wrapper.find('[data-testid="comparison-ranking"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('没有可对比的口径：不读取后端，说明口径来自已加载的证据', async () => {
    const fetch = api()
    const wrapper = await mountPanel(fetch, { items: [] })
    expect(wrapper.find('[data-testid="comparison-no-scope"]').text()).toContain('口径')
    expect(fetch).not.toHaveBeenCalled()
    wrapper.unmount()
  })
})

describe('渠道质量对比：趋势', () => {
  it('每日趋势给出文字摘要与键盘可读的数据表；缺测为“—”，真实 0% 保留，样本少单列', async () => {
    const wrapper = await mountPanel(api())
    const plot = wrapper.find('[data-testid="trend-plot"]')
    expect(plot.attributes('role')).toBe('img')
    expect(plot.attributes('aria-label')).toContain('完整数值见下方数据表')

    const table = wrapper.find('[data-testid="trend-table"] table')
    const headers = table.findAll('thead th').map((cell) => cell.text())
    // 渠道按稳定 ID 排序（服务端顺序）；未知归属永远在最后。
    expect(headers).toEqual(['日期', 'Cedar API', '雾岛 API', 'Riverline', '未知归属'])
    const row = (date: string) => wrapper.find(`[data-table-day="${date}"]`).element.closest('tr')!
    // 12-03：Cedar 4/10 = 40%；Riverline 6 轮完成不足 10 轮 → 样本少；其余无记录。
    expect(row('2026-12-03').textContent).toContain('40%')
    expect(row('2026-12-03').textContent).toContain('样本少')
    // 12-01 没有任何记录：全是“—”。
    expect(row('2026-12-01').textContent!.match(/—/g)).toHaveLength(4)
    expect(row('2026-12-01').textContent).not.toContain('0%')
    wrapper.unmount()
  })

  it('趋势里没有动画类，动效偏好由 motion-reduce 兜底；日期选择器可用键盘操作', async () => {
    const wrapper = await mountPanel(api())
    expect(wrapper.html()).not.toMatch(/animate-(?!spin)/)
    const select = wrapper.find('[data-testid="date-select"]')
    expect(select.element.tagName).toBe('SELECT')
    expect(wrapper.find('label[for="comparison-date-select"]').exists()).toBe(true)
    wrapper.unmount()
  })
})

describe('渠道质量对比：渠道 → 日期 → 精确分组与逐轮证据', () => {
  it('选渠道再选日期：Cedar 12-03 为 4/10，Pro 号池 0/6，默认分组 4/4，另有 1 轮证据不足', async () => {
    const fetch = api()
    const wrapper = await mountPanel(fetch)
    expect(wrapper.find('[data-testid="drill-hint"]').exists()).toBe(true)

    await pickChannel(wrapper, 'cedar')
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: 'cedar', date: null })
    expect(wrapper.find('[data-testid="drill-channel"]').text()).toBe('Cedar API')
    expect(wrapper.find('[data-testid="drill-date"]').text()).toBe('整个窗口')

    await pickDate(wrapper, '2026-12-03')
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: 'cedar', date: '2026-12-03' })
    expect(wrapper.find('[data-testid="drill-date"]').text()).toBe('2026-12-03')

    const groups = wrapper.findAll('[data-testid="drill-group"]')
    expect(groups).toHaveLength(2)
    const byName = (name: string) => groups.find((group) => group.find('[data-testid="group-title"]').text() === name)!
    expect(byName('Pro 号池').find('[data-metric="pass_rate"]').text()).toContain('0%')
    expect(byName('Pro 号池').find('[data-metric="pass_rate"]').text()).toContain('0/6 轮通过')
    expect(byName('默认分组').find('[data-metric="pass_rate"]').text()).toContain('100%')
    expect(byName('默认分组').find('[data-metric="pass_rate"]').text()).toContain('4/4 轮通过')
    expect(byName('默认分组').text()).toContain('1 轮证据不足')
    // 汇总排行不因下钻而改变。
    expect(rankedRows(wrapper)[0]!.text()).toContain('16/22 轮通过')
    wrapper.unmount()
  })

  it('趋势里点某一天（指针）、日期选择器、前后按钮都能选日期；再点同一天取消', async () => {
    const fetch = api()
    const wrapper = await mountPanel(fetch)
    await wrapper.find('[data-day="2026-12-04"]').trigger('click')
    await flushPromises()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ date: '2026-12-04' })
    // 只选了日期：下钻覆盖全部渠道。
    expect(wrapper.find('[data-testid="drill-channel"]').text()).toBe('全部渠道')

    await wrapper.find('[aria-label="下一天"]').trigger('click')
    await flushPromises()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ date: '2026-12-05' })

    await wrapper.find('[data-testid="date-select"]').setValue('2026-12-01')
    await flushPromises()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ date: '2026-12-01' })

    await wrapper.find('[data-day="2026-12-01"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="comparison-drill"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('逐轮证据：分页明细写明“已加载 x / 共 y”，加载更多沿用游标，不改变汇总分母', async () => {
    const fetch = api(cedarScenario(), { limit: 5 })
    const wrapper = await mountPanel(fetch)
    await pickChannel(wrapper, 'cedar')
    expect(wrapper.find('[data-testid="evidence-loaded"]').text()).toContain('已加载 5 / 共 23 轮逐轮证据')

    await wrapper.find('[data-testid="load-more-evidence"]').trigger('click')
    await flushPromises()
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: 'cedar', after: 5 })
    expect(wrapper.find('[data-testid="evidence-loaded"]').text()).toContain('已加载 10 / 共 23 轮逐轮证据')
    expect(rankedRows(wrapper)[0]!.text()).toContain('16/22 轮通过')
    expect(wrapper.find('[data-testid="comparison-drill"]').text()).toContain('分页只影响明细列表')
    wrapper.unmount()
  })

  it('逐轮证据行显示所选测项自己的结果；“查看证据”交给既有证据抽屉，条目没有授权快照', async () => {
    const wrapper = await mountPanel(api())
    await pickChannel(wrapper, 'cedar')
    await pickDate(wrapper, '2026-12-03')
    const group = wrapper.findAll('[data-testid="drill-group"]').find((entry) => entry.text().includes('Pro 号池'))!
    const rows = group.findAll('[data-testid="round-row"]')
    expect(rows).toHaveLength(6)
    expect(rows[0]!.text()).toContain('未通过')
    expect(rows[0]!.text()).toContain('请求超时')
    await rows[0]!.find('button').trigger('click')
    const emitted = wrapper.emitted('open-evidence')!
    expect(emitted).toHaveLength(1)
    const item = emitted[0]![0] as { snapshot: unknown; source: string; id: number }
    expect(item.snapshot).toBeNull()
    expect(item.source).toBe('authorized_trial')
    wrapper.unmount()
  })
})

describe('渠道质量对比：渠道入口只认精确 ID', () => {
  it('精确渠道 ID + 分组 ID 才有入口；管理员才有“编辑渠道”', async () => {
    const wrapper = await mountPanel(api())
    await pickChannel(wrapper, 'cedar')
    const open = wrapper.findAll('[data-testid="open-channel-groups"]')
    expect(open).toHaveLength(2)
    expect(wrapper.find('[data-testid="open-channel-edit"]').exists()).toBe(false)
    await open[0]!.trigger('click')
    expect(wrapper.emitted('open-channel')![0]![0]).toEqual({ siteId: 'cedar', intent: 'groups' })
    wrapper.unmount()

    const admin = await mountPanel(api(), { canEditChannel: true })
    await pickChannel(admin, 'cedar')
    await admin.find('[data-testid="open-channel-edit"]').trigger('click')
    expect(admin.emitted('open-channel')![0]![0]).toEqual({ siteId: 'cedar', intent: 'edit' })
    admin.unmount()
  })

  it('未知归属：单列、可下钻查看，但没有任何渠道入口，也不按名称猜测', async () => {
    const wrapper = await mountPanel(api(), { canEditChannel: true })
    await pickChannel(wrapper, 'unknown')
    expect(wrapper.find('[data-testid="drill-channel"]').text()).toBe('未知归属')
    expect(wrapper.find('[data-testid="open-channel-groups"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="open-channel-edit"]').exists()).toBe(false)
    const group = wrapper.find('[data-testid="drill-group"]')
    expect(group.find('[data-testid="group-title"]').text()).toBe('未确认分组')
    expect(group.text()).toContain('没有渠道入口')
    wrapper.unmount()
  })

  it('不合规的站点 ID 不提供入口', async () => {
    const rounds = cedarScenario().map((round) =>
      round.channel === 'cedar' ? { ...round, channel: 'bad id/with space' } : round,
    )
    const wrapper = await mountPanel(api(rounds))
    await wrapper.find('[data-channel="bad id/with space"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="open-channel-groups"]').exists()).toBe(false)
    wrapper.unmount()
  })
})

describe('渠道质量对比：口径、来源与版本分开', () => {
  it('来源不合并：正式实测与模拟各自读取，模拟明确标“非正式”', async () => {
    const fetch = api()
    const simulation = { ...baseQuery(), source: 'simulation' as const }
    const wrapper = await mountPanel(fetch, { items: [loadedItem(1), loadedItem(2, simulation)] })
    expect(fetch.mock.calls[0]![1].source).toBe('authorized_trial')
    await wrapper.find('[data-source="simulation"]').trigger('click')
    await flushPromises()
    expect(fetch.mock.calls.at(-1)![1].source).toBe('simulation')
    expect(wrapper.find('[data-testid="scope-source"]').text()).toContain('模拟 · 非正式')
    wrapper.unmount()
  })

  it('同一来源下版本不同：分开选择，切换版本即重新读取并清除选择', async () => {
    const fetch = api()
    const v2 = baseQuery({ sampleBankVersion: 'fixed-v2' })
    const wrapper = await mountPanel(fetch, { items: [loadedItem(1), loadedItem(2), loadedItem(3, v2)] })
    const select = wrapper.find('[data-testid="select-version"]')
    expect(select.exists()).toBe(true)
    expect(select.text()).toContain('题库 fixed-v1')
    expect(select.text()).toContain('题库 fixed-v2')

    await pickChannel(wrapper, 'cedar')
    const options = select.findAll('option')
    await select.setValue(options.find((option) => option.text().includes('fixed-v2'))!.element.value)
    await flushPromises()
    expect(fetch.mock.calls.at(-1)![1].sampleBankVersion).toBe('fixed-v2')
    expect(fetch.mock.calls.at(-1)![2]).toMatchObject({ channelId: null, date: null })
    expect(wrapper.find('[data-testid="comparison-drill"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('时间范围与时区改变后用新的窗口读取', async () => {
    const fetch = api()
    const wrapper = await mountPanel(fetch)
    await wrapper.find('[data-testid="select-window"]').setValue('14')
    await flushPromises()
    const base = fetch.mock.calls.at(-1)![1]
    expect(Date.parse(base.until) - Date.parse(base.from)).toBe(14 * 86_400_000)

    await wrapper.find('[data-testid="select-timezone"]').setValue('UTC')
    await flushPromises()
    expect(fetch.mock.calls.at(-1)![1].timezone).toBe('UTC')
    expect(wrapper.find('[data-testid="scope-window"]').text()).toContain('UTC')
    wrapper.unmount()
  })
})

describe('渠道质量对比：错误与撤权', () => {
  it('403：此前读到的汇总与下钻全部清除，明确提示读取授权已撤销', async () => {
    let revoked = false
    const fetch = vi.fn<Fetch>(async (_key, base, drill) => {
      if (revoked) throw new QualityApiError('forbidden', 403)
      return buildResponse(cedarScenario(), base, drill)
    })
    const wrapper = await mountPanel(fetch as ReturnType<typeof api>)
    await pickChannel(wrapper, 'cedar')
    expect(wrapper.find('[data-testid="comparison-drill"]').exists()).toBe(true)

    revoked = true
    await pickDate(wrapper, '2026-12-03')
    const alert = wrapper.find('[data-testid="comparison-revoked"]')
    expect(alert.text()).toContain('读取授权已撤销或不足')
    expect(alert.text()).toContain('已清除')
    expect(wrapper.find('[data-testid="comparison-ranking"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="comparison-trend"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="comparison-drill"]').exists()).toBe(false)
    // 重试没有意义：不提供重试按钮。
    expect(alert.text()).not.toContain('重试')
    wrapper.unmount()
  })

  it('范围过大（422）：显示服务端说明与 31 天、1000 轮的限制，可重试', async () => {
    const fetch = vi.fn<Fetch>(async () => {
      throw new QualityApiError('invalid', 422, '候选轮次超过 1000，请缩小时间窗口')
    })
    const wrapper = await mountPanel(fetch as ReturnType<typeof api>)
    const alert = wrapper.find('[data-testid="comparison-error"]')
    expect(alert.text()).toContain('对比范围无效或超出上限')
    expect(alert.text()).toContain('候选轮次超过 1000')
    expect(wrapper.find('[data-testid="comparison-ranking"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('响应与请求对不上：拒绝展示，不显示任何无法复算的数字', async () => {
    const fetch = vi.fn<Fetch>(async () => {
      throw new QualityApiError('invalid_response')
    })
    const wrapper = await mountPanel(fetch as ReturnType<typeof api>)
    expect(wrapper.find('[data-testid="comparison-error"]').text()).toContain('无法核对')
    expect(wrapper.text()).not.toContain('%')
    wrapper.unmount()
  })

  it('下钻读取失败：保留排行与趋势，下钻区给出错误与重试，不显示旧选择的内容', async () => {
    let failing = false
    const fetch = vi.fn<Fetch>(async (_key, base, drill) => {
      if (failing && drill.channelId !== null) throw new QualityApiError('unavailable', 503)
      return buildResponse(cedarScenario(), base, drill)
    })
    const wrapper = await mountPanel(fetch as ReturnType<typeof api>)
    failing = true
    await pickChannel(wrapper, 'riverline')
    expect(rankedRows(wrapper)).toHaveLength(2)
    const drill = wrapper.find('[data-testid="comparison-drill"]')
    expect(drill.text()).toContain('质量服务暂不可用')
    expect(drill.find('[data-testid="drill-group"]').exists()).toBe(false)

    failing = false
    await drill.findAll('button').find((button) => button.text() === '重试')!.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="drill-group"]').exists()).toBe(true)
    wrapper.unmount()
  })
})

describe('渠道质量对比：撤权事件与口径发现范围', () => {
  it('加载更多时被撤权（403 与 401）：清除下钻并向父层发出明确的 revoke 事件', async () => {
    for (const failure of [new QualityApiError('forbidden', 403), new QualityApiError('unauthorized', 401)]) {
      let revoked = false
      const fetch = vi.fn<Fetch>(async (_key, base, drill) => {
        if (revoked) throw failure
        return buildResponse(cedarScenario(), base, { ...drill, limit: 5 })
      })
      const wrapper = await mountPanel(fetch as ReturnType<typeof api>)
      await pickChannel(wrapper, 'cedar')
      expect(wrapper.emitted('revoke')).toBeUndefined()

      revoked = true
      await wrapper.find('[data-testid="load-more-evidence"]').trigger('click')
      await flushPromises()
      expect(wrapper.emitted('revoke')).toHaveLength(1)
      expect(wrapper.find('[data-testid="comparison-revoked"]').exists()).toBe(true)
      expect(wrapper.find('[data-testid="comparison-drill"]').exists()).toBe(false)
      wrapper.unmount()
    }
  })

  it('没有口径（已加载为空）：不隐藏入口，写明无可比历史、范围只来自已加载证据，并给出安全入口', async () => {
    const fetch = api()
    const wrapper = await mountPanel(fetch, { items: [], hasMore: true, canClearFilters: true })
    const empty = wrapper.find('[data-testid="comparison-no-scope"]')
    expect(wrapper.find('[data-testid="channel-comparison"]').exists()).toBe(true)
    expect(empty.text()).toContain('暂无可比历史')
    expect(empty.text()).toContain('已加载的 0 条')
    expect(empty.text()).toContain('不是全部历史')
    expect(empty.text()).toContain('还有未加载的证据')
    expect(empty.text()).not.toContain('没有数据')
    expect(fetch).not.toHaveBeenCalled()

    await empty.findAll('button').find((button) => button.text() === '加载更多证据')!.trigger('click')
    await empty.findAll('button').find((button) => button.text() === '清除筛选')!.trigger('click')
    expect(wrapper.emitted('load-more')).toHaveLength(1)
    expect(wrapper.emitted('clear-filters')).toHaveLength(1)
    wrapper.unmount()
  })

  it('没有更多可加载也没有筛选时不给多余入口；加载中时“加载更多”不可再点', async () => {
    const wrapper = await mountPanel(api(), { items: [] })
    expect(wrapper.find('[data-testid="comparison-no-scope"]').findAll('button')).toHaveLength(0)
    await wrapper.setProps({ hasMore: true, loadingMore: true })
    const button = wrapper.find('[data-testid="comparison-no-scope"]').findAll('button')[0]!
    expect(button.attributes('disabled')).toBeDefined()
    wrapper.unmount()
  })

  it('有口径时常驻说明：模型、测项、来源与四项版本只从已加载的历史证据发现，不代表全历史', async () => {
    const wrapper = await mountPanel(api(), { items: [loadedItem(1), loadedItem(2)], hasMore: true })
    const note = wrapper.find('[data-testid="scope-discovery-note"]')
    expect(note.exists()).toBe(true)
    expect(note.text()).toContain('只从已加载的 2 条')
    expect(note.text()).toContain('不是全部历史')
    expect(note.text()).toContain('还有未加载的证据')
    await note.findAll('button').find((button) => button.text() === '加载更多证据')!.trigger('click')
    expect(wrapper.emitted('load-more')).toHaveLength(1)

    await wrapper.setProps({ hasMore: false })
    expect(wrapper.find('[data-testid="scope-discovery-note"]').text()).not.toContain('还有未加载的证据')
    wrapper.unmount()
  })
})
