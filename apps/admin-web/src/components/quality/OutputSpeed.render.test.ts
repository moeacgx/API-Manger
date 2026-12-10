import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ComparisonApi, ComparisonBase, ComparisonDrillRequest } from '@/api/quality-comparison'
import { baseQuery, buildResponse, cedarScenario, loadedItem } from '@/api/quality-comparison-fixtures'
import { fingerprintItem } from '@/lib/quality-fingerprint-fixtures'
import ChannelComparisonPanel from './ChannelComparisonPanel.vue'
import { parseOutputPerformance, parseRoundEvidence } from '@/api/quality-round-evidence'
import { SPEED_EXCLUSION_LABELS, sampleExclusion, summarizeSamples, type SpeedExclusion } from '@/lib/quality-speed'
import EvidenceDrawer from './EvidenceDrawer.vue'
import wire from './output-speed-wire.fixture.json'

// 测速展示闭环：真实解析（合同替身）+ 组件渲染。合成数字只验证展示规则，不代表真实供应商成绩。

afterEach(() => {
  document.body.innerHTML = ''
})

function textStream(partial: Record<string, unknown> = {}) {
  return {
    version: 1,
    mode: 'text_stream',
    output_tokens: 120,
    output_token_source: 'completion_tokens',
    request_duration_ms: 3000,
    first_text_ms: 1000,
    last_text_ms: 3000,
    post_first_output_tokens: 119,
    first_preview_ms: null,
    final_image_ms: null,
    ...partial,
  }
}

describe('逐轮证据抽屉：测速', () => {
  async function open(mutate: (samples: any[]) => void, kind = 'model_authenticity') {
    const item = fingerprintItem((d: any) => {
      const check = d.evidence.checks[0]
      check.kind = kind
      for (const sample of check.samples) {
        sample.request_attempted = true
        sample.latency_ms = 3000
      }
      mutate(check.samples)
      check.statistics.attempted = check.samples.length
      check.statistics.successful = check.samples.filter((sample: any) => sample.outcome === 'passed').length
      d.evidence = parseRoundEvidence(d.evidence)
    })
    const wrapper = mount(EvidenceDrawer, { props: { item, lineName: '线路 A' }, attachTo: document.body })
    await flushPromises()
    return wrapper
  }

  function speedCells(): string[] {
    return Array.from(document.body.querySelectorAll('[data-testid="sample-speed"]')).map((cell) =>
      (cell.textContent ?? '').replace(/\s+/g, ' ').trim(),
    )
  }

  it('每个样本显示计数与时长；本轮汇总按总输出 ÷ 总时长加权并写明有效样本数', async () => {
    const wrapper = await open((samples) => {
      samples[0].output_performance = textStream()
      // 第二个样本：旧记录，没有测速字段。
      delete samples[1].output_performance
      // 第三个样本：超时失败。
      samples[2].latency_ms = null
      samples[2].outcome = 'failed'
      samples[2].output_performance = textStream()
    })
    const cells = speedCells()
    expect(cells[0]).toContain('流式文本')
    expect(cells[0]).toContain('平均 40 token/s（120 token / 3 秒）')
    expect(cells[0]).toContain('首字后 59.5 token/s')
    expect(cells[0]).toContain('首字 1 秒')
    expect(cells[1]).toBe('历史记录（测速上线前）')
    expect(cells[2]).toBe('请求失败或超时')

    const summary = document.body.querySelector('[data-testid="output-speed"]')!
    const request = summary.querySelector('[data-speed="request"]')!.textContent!
    expect(request).toContain('40 token/s')
    expect(request).toContain('1 个样本 · 120 token / 3 秒')
    expect(summary.querySelector('[data-speed="post_first"]')!.textContent).toContain('59.5 token/s')
    expect(summary.querySelector('[data-speed="first_text"]')!.textContent).toContain('1 秒')
    const excluded = summary.querySelector('[data-testid="output-speed-excluded"]')!.textContent!
    expect(excluded).toContain('历史记录（测速上线前） 1')
    expect(excluded).toContain('请求失败或超时 1')
    wrapper.unmount()
  })

  it('HTML 待人工复核且缺输出用量时仍显示首字', async () => {
    const wrapper = await open((samples) => {
      Object.assign(samples[0], { outcome: 'insufficient_evidence', reason: 'manual_review_required', latency_ms: null })
      samples[0].output_performance = textStream({ output_tokens: null, output_token_source: null, post_first_output_tokens: null })
    }, 'html_drawing')
    const cell = speedCells()[0]!
    expect(cell).toContain('平均：缺输出用量')
    expect(cell).toContain('首字 1 秒')
    expect(cell).not.toContain('0 token/s')
    wrapper.unmount()
  })

  it('真实的 0 token 显示 0 token/s', async () => {
    const wrapper = await open((samples) => {
      samples[0].output_performance = textStream({ output_tokens: 0, post_first_output_tokens: 0 })
    })
    expect(speedCells()[0]).toContain('平均 0 token/s（0 token / 3 秒）')
    wrapper.unmount()
  })

  it('原生图片：首张预览与最终成图；只返回最终图时不出现首张预览', async () => {
    const image = { output_tokens: null, output_token_source: null, first_text_ms: null, last_text_ms: null, post_first_output_tokens: null }
    const wrapper = await open((samples) => {
      for (const sample of samples.slice(0, 2)) {
        Object.assign(sample, { outcome: 'insufficient_evidence', reason: 'manual_review_required', latency_ms: null })
      }
      samples[0].output_performance = textStream({ ...image, mode: 'image_stream', first_preview_ms: 1800, final_image_ms: 2900 })
      samples[1].output_performance = textStream({ ...image, mode: 'image_final', final_image_ms: 2500 })
    }, 'image_generation')
    const cells = speedCells()
    expect(cells[0]).toContain('首张预览 1.8 秒')
    expect(cells[0]).toContain('最终成图 2.9 秒')
    expect(cells[0]).not.toContain('平均')
    expect(cells[1]).toContain('仅最终图')
    expect(cells[1]).toContain('最终成图 2.5 秒')
    expect(cells[1]).not.toContain('首张预览')
    wrapper.unmount()
  })

  it('共享脱敏样本经过正式解码后，明细和逐轮汇总与 Rust 一致', async () => {
    const wrapper = await open((samples) => {
      const template = samples[0]
      samples.splice(0, samples.length, ...wire.cases.map((entry, index) => {
        const sample = {
          ...template,
          sample_id: 'wire-' + index,
          outcome: entry.failed ? 'failed' : 'insufficient_evidence',
          reason: entry.failed ? 'timeout' : 'manual_review_required',
          http_status: entry.failed ? null : 200,
        }
        const raw: Record<string, unknown> = { ...wire.base, ...entry.patch }
        if (entry.remove) delete raw[entry.remove]
        if (entry.projected === 'invalid') {
          expect(parseOutputPerformance(raw, 'html_drawing')).toBe('invalid')
          sample.output_performance = 'invalid'
        } else if (entry.projected !== 'historical') {
          sample.output_performance = entry.projected === 'base' ? wire.base : raw
        }
        return sample
      }))
    }, 'html_drawing')
    const samples = wrapper.props('item')?.evidence?.checks[0]?.samples ?? []
    const cells = speedCells()
    for (const [index, entry] of wire.cases.entries()) {
      expect(sampleExclusion(samples[index]!, 'html_drawing')).toBe(entry.exclusion)
      if (entry.exclusion) expect(cells[index]).toContain(SPEED_EXCLUSION_LABELS[entry.exclusion as SpeedExclusion])
    }
    expect(cells[5]).toContain('首字 0 毫秒')
    expect(cells[6]).toContain('平均 0 token/s（0 token / 2 秒）')
    const output = document.body.querySelector('[data-testid="output-speed"]')!
    expect(output.textContent).toContain('2 个样本 · 12 token / 7 秒')
    expect(output.textContent).toContain('2 个样本 · 7 token / 2 秒')
    expect(output.querySelector('[data-testid="output-speed-excluded"]')!.textContent).toContain('测速记录不自洽 6')
    expect(output.textContent).not.toContain('private_')
    wrapper.unmount()
  })

  it.each(wire.cumulativeCases)('$name', async (entry) => {
    const wrapper = await open((samples) => {
      const template = { ...samples[0], outcome: 'insufficient_evidence', reason: 'manual_review_required' }
      const patches = [...entry.patches, { output_token_source: 'output_tokens' }]
      samples.splice(0, samples.length, ...patches.map((patch, index) => ({
        ...template,
        sample_id: `cumulative-${index}`,
        output_performance: { ...wire.base, ...patch },
      })))
    }, 'html_drawing')
    const samples = wrapper.props('item')!.evidence!.checks[0]!.samples
    expect(samples.map((sample) => sampleExclusion(sample, 'html_drawing')))
      .toEqual(Array.from({ length: entry.patches.length + 1 }, () => null))
    const summary = summarizeSamples(samples, 'html_drawing')
    const [primary, independent] = summary.buckets
    expect(primary).toMatchObject({
      request: entry.request, post_first: entry.post_first, first_text: entry.first_text,
    })
    expect(summary.excluded.invalid).toBe(entry.invalid)
    expect(independent?.request).toEqual({ samples: 1, tokens: 0, duration_ms: 2000 })
    const excluded = document.body.querySelector('[data-testid="output-speed-excluded"]')
    if (entry.invalid > 0) {
      expect(excluded?.textContent).toContain(`${SPEED_EXCLUSION_LABELS.invalid} ${entry.invalid}`)
    } else {
      expect(excluded).toBeNull()
    }
    const bucket = document.body.querySelector('[data-bucket="text_stream|completion_tokens"]')!
    expect(bucket.querySelector('[data-speed="request"] dd')?.textContent?.trim())
      .toBe(entry.request.samples ? '1000 token/s' : '未测得')
    expect(bucket.querySelector('[data-speed="post_first"] dd')?.textContent?.trim())
      .toBe(entry.post_first.samples
        ? `${(entry.post_first.tokens / entry.post_first.duration_ms) * 1000} token/s`
        : '未测得')
    expect(bucket.querySelector('[data-speed="first_text"] dd')?.textContent?.trim())
      .toBe(entry.first_text.p95_ms + ' 毫秒')
    expect(document.body.querySelector('[data-bucket="text_stream|output_tokens"] [data-speed="request"] dd')?.textContent?.trim())
      .toBe('0 token/s')
    wrapper.unmount()
  })

  it('全部样本都是旧记录：不显示测速汇总，样本列标出历史', async () => {
    const wrapper = await open(() => {})
    expect(document.body.querySelector('[data-testid="output-speed"]')).toBeNull()
    expect(speedCells().every((cell) => cell === '历史记录（测速上线前）')).toBe(true)
    wrapper.unmount()
  })
})

// ---- 渠道比较 ----

type Fetch = ComparisonApi['fetchChannelComparison']
const NOW = () => new Date('2026-12-06T06:00:00Z')

function streamBucket(samples: number, tokens: number, duration: number, source = 'completion_tokens') {
  return {
    mode: 'text_stream',
    output_token_source: source,
    request: { samples, tokens: samples ? tokens : 0, duration_ms: samples ? duration : 0 },
    post_first: { samples: 0, tokens: 0, duration_ms: 0 },
    first_text: { samples, p95_ms: samples ? 900 : null },
    first_preview: { samples: 0, p95_ms: null },
    final_image: { samples: 0, p95_ms: null },
  }
}

function finalBucket(samples: number, tokens: number, duration: number) {
  return {
    mode: 'text_final',
    output_token_source: 'completion_tokens',
    request: { samples, tokens, duration_ms: duration },
    post_first: { samples: 0, tokens: 0, duration_ms: 0 },
    first_text: { samples: 0, p95_ms: null },
    first_preview: { samples: 0, p95_ms: null },
    final_image: { samples: 0, p95_ms: null },
  }
}

const EXCLUDED = { historical: 0, missing_usage: 0, zero_duration: 0, failed: 0, not_applicable: 0, invalid: 0 }

/** 服务端按全范围聚合后的测速（替身）：按渠道 ID 注入渠道、分组与单条明细汇总。 */
const SPEEDS: Record<string, unknown> = {
  // Cedar：12 个样本，总 1440 token / 36000 ms = 40 token/s；另有非流式桶。
  cedar: { version: 1, buckets: [streamBucket(12, 1440, 36_000), finalBucket(4, 400, 5000)], excluded: { ...EXCLUDED, historical: 3, failed: 1 } },
  // Riverline：8 个样本，总 960 token / 16000 ms = 60 token/s。
  riverline: { version: 1, buckets: [streamBucket(8, 960, 16_000)], excluded: EXCLUDED },
  // 雾岛：有这个桶但没有有效的整次平均样本（例如全部缺用量）。
  mist: { version: 1, buckets: [{ ...streamBucket(0, 0, 0), first_text: { samples: 2, p95_ms: 1200 } }], excluded: { ...EXCLUDED, missing_usage: 2 } },
}

function speedApi(options: { inject?: boolean; limit?: number; speeds?: Record<string, unknown> } = {}) {
  const inject = options.inject ?? true
  const speeds = options.speeds ?? SPEEDS
  return vi.fn<Fetch>(async (_key, base: ComparisonBase, drill: ComparisonDrillRequest) => {
    // 小页尺寸只为凑出“还有更多明细”：服务端与严格解码必须看到同一个 drill，否则整份响应会被判不合法。
    const effective: ComparisonDrillRequest = options.limit ? { ...drill, limit: options.limit } : drill
    const value = JSON.parse(JSON.stringify(buildResponse(cedarScenario(), base, effective)))
    if (inject) {
      for (const channel of value.channels) {
        const speed = speeds[channel.channel_id ?? 'unknown']
        if (speed) channel.summary.output_speed = speed
      }
      for (const group of value.groups) {
        if (group.channel_id && speeds[group.channel_id]) group.summary.output_speed = speeds[group.channel_id]
      }
      for (const item of value.evidence.items) {
        item.summary.output_speed = { version: 1, buckets: [streamBucket(1, 120, 3000)], excluded: EXCLUDED }
      }
    }
    // 经过与线上相同的严格解码：替身数据也必须满足合同。
    const { parseChannelComparison } = await import('@/api/quality-comparison')
    return parseChannelComparison(value, 'p1', base, effective)
  })
}

async function mountPanel(fetch: ReturnType<typeof speedApi>) {
  const wrapper = mount(ChannelComparisonPanel, {
    props: {
      planKey: 'p1',
      planVersion: 2,
      items: [loadedItem(1, baseQuery()), loadedItem(2, baseQuery())],
      api: { fetchChannelComparison: fetch },
      now: NOW,
    },
    attachTo: document.body,
  })
  await flushPromises()
  return wrapper
}

type Wrapper = Awaited<ReturnType<typeof mountPanel>>

function speedTable(wrapper: Wrapper): string {
  return wrapper.find('[data-testid="comparison-speed"]').text().replace(/\s+/g, ' ')
}

describe('渠道比较：测速', () => {
  it('先按精确速率排名，单样本仍有参考值，有效零保留名次', async () => {
    const wrapper = await mountPanel(speedApi({ speeds: {
      cedar: { version: 1, buckets: [streamBucket(2, 10_003, 100_000)], excluded: EXCLUDED },
      riverline: { version: 1, buckets: [streamBucket(2, 10_004, 100_000)], excluded: EXCLUDED },
      mist: { version: 1, buckets: [streamBucket(2, 0, 100_000)], excluded: EXCLUDED },
      unknown: { version: 1, buckets: [streamBucket(1, 100, 1000)], excluded: EXCLUDED },
    } }))
    const ranked = wrapper.findAll('[data-testid="speed-row"]')
    expect(ranked.map((row) => row.attributes('data-channel'))).toEqual(['riverline', 'cedar', 'mist'])
    expect(ranked.map((row) => row.find('[data-speed="request"] span').text())).toEqual(['100 token/s', '100 token/s', '0 token/s'])
    const reference = wrapper.get('[data-testid="speed-row-unranked"][data-channel="unknown"]')
    expect(reference.text()).toContain('样本少')
    expect(reference.find('[data-speed="request"]').text()).toContain('1 个 · 100 token / 1 秒')
    wrapper.unmount()
  })

  it('共享 Rust 聚合经正式解码保留全量分子分母、排除原因和无用量的零时刻', async () => {
    const wrapper = await mountPanel(speedApi({ speeds: { cedar: wire.outputSpeed } }))
    const row = wrapper.get('[data-testid="speed-row"][data-channel="cedar"]')
    expect(row.get('[data-speed="request"]').text()).toContain('2 个 · 12 token / 7 秒')
    expect(row.get('[data-speed="post_first"]').text()).toContain('2 个 · 7 token / 2 秒')
    await row.get('button').trigger('click')
    await flushPromises()
    const excluded = wrapper.get('[data-testid="group-speed"] [data-testid="output-speed-excluded"]')
    expect(excluded.text()).toContain('测速记录不自洽 6')
    expect(excluded.text()).toContain('缺输出用量 1')
    expect(excluded.text()).toContain('请求失败或超时 1')
    expect(excluded.text()).toContain('历史记录（测速上线前） 1')
    const timing = wrapper.findAll('[data-testid="speed-bucket-switch"] button').find((button) => button.text().includes('无输出用量'))!
    await timing.trigger('click')
    const onlyTiming = wrapper.get('[data-testid="speed-row-unranked"][data-channel="cedar"]')
    expect(onlyTiming.get('[data-speed="first_text"]').text()).toContain('0 毫秒')
    expect(onlyTiming.text()).toContain('未进入排序')
    wrapper.unmount()
  })

  it('精确相等的比率按稳定渠道顺序排名', async () => {
    const wrapper = await mountPanel(speedApi({ speeds: {
      cedar: { version: 1, buckets: [streamBucket(2, 10_003, 100_000)], excluded: EXCLUDED },
      riverline: { version: 1, buckets: [streamBucket(2, 20_006, 200_000)], excluded: EXCLUDED },
    } }))
    expect(wrapper.findAll('[data-testid="speed-row"]').map((row) => row.attributes('data-channel')))
      .toEqual(['cedar', 'riverline'])
    wrapper.unmount()
  })

  it('同一口径内按全范围加权速度从快到慢排序，显示有效样本数与总量；无有效样本的渠道不进排序', async () => {
    const wrapper = await mountPanel(speedApi())
    const ranked = wrapper.findAll('[data-testid="speed-row"]')
    expect(ranked.map((row) => row.attributes('data-channel'))).toEqual(['riverline', 'cedar'])
    expect(ranked[0]!.find('[data-speed="request"]').text()).toContain('60 token/s')
    expect(ranked[0]!.find('[data-speed="request"]').text()).toContain('8 个 · 960 token / 16 秒')
    expect(ranked[1]!.find('[data-speed="request"]').text()).toContain('40 token/s')
    expect(ranked[1]!.find('[data-speed="request"]').text()).toContain('12 个 · 1,440 token / 36 秒')

    const unranked = wrapper.findAll('[data-testid="speed-row-unranked"]')
    expect(unranked.map((row) => row.attributes('data-channel'))).toEqual(['mist'])
    expect(unranked[0]!.text()).toContain('未进入排序')
    expect(unranked[0]!.find('[data-speed="request"]').text()).toBe('未测得')
    expect(unranked[0]!.find('[data-speed="first_text"]').text()).toContain('1.2 秒')
    // 未知归属在这个口径下没有测速：单独列出，不当 0。
    expect(wrapper.find('[data-testid="speed-absent-channels"]').text()).toContain('未知归属')
    // 逐格核对取值：只有真正测得的整数速度，没有把缺测写成 0 token/s（60 token/s 不因结尾是 0 而误判）。
    const values = wrapper
      .findAll('[data-testid^="speed-row"] [data-speed]')
      .map((cell) => cell.find('span').text())
    expect(values.length).toBeGreaterThan(0)
    expect(values.filter((value) => value === '0 token/s')).toEqual([])
    expect(values).toContain('60 token/s')
    expect(values).toContain('未测得')
    wrapper.unmount()
  })

  it('流式与非流式分开比较：切换口径后只显示该桶的渠道', async () => {
    const wrapper = await mountPanel(speedApi())
    const switcher = wrapper.find('[data-testid="speed-bucket-switch"]')
    expect(switcher.exists()).toBe(true)
    await switcher.find('[data-bucket="text_final|completion_tokens"]').trigger('click')
    const rows = wrapper.findAll('[data-testid="speed-row"]')
    expect(rows.map((row) => row.attributes('data-channel'))).toEqual(['cedar'])
    // 400 token / 5000 ms = 80 token/s；非流式没有首字列。
    expect(rows[0]!.find('[data-speed="request"]').text()).toContain('80 token/s')
    expect(rows[0]!.find('[data-speed="first_text"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="speed-absent-channels"]').text()).toContain('Riverline')
    wrapper.unmount()
  })

  it('旧响应没有 output_speed：显示未测得，不显示 0，也不影响通过率排行', async () => {
    const wrapper = await mountPanel(speedApi({ inject: false }))
    expect(wrapper.find('[data-testid="comparison-speed-absent"]').text()).toContain('未测得')
    expect(wrapper.find('[data-testid="speed-table"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="ranked-list"] li').length).toBeGreaterThan(0)
    wrapper.unmount()
  })

  it('下钻：分组显示全范围测速，逐轮行显示该轮平均；翻明细页不改变测速汇总', async () => {
    const fetch = speedApi({ limit: 2 })
    const wrapper = await mountPanel(fetch)
    const before = speedTable(wrapper)
    await wrapper.find('[data-testid="comparison-ranking"] [data-channel="cedar"]').trigger('click')
    await flushPromises()

    const group = wrapper.find('[data-testid="group-speed"]')
    expect(group.exists()).toBe(true)
    expect(group.text()).toContain('40 token/s')
    expect(group.text()).toContain('该分组全范围')

    const rounds = wrapper.find('[data-testid="group-rounds"]')
    expect(rounds.find('[data-testid="round-speed"]').text()).toContain('流式文本 40 token/s')

    const calls = fetch.mock.calls.length
    const more = wrapper.find('[data-testid="load-more-evidence"]')
    expect(more.exists()).toBe(true)
    await more.trigger('click')
    await flushPromises()
    expect(fetch.mock.calls.length).toBe(calls + 1)
    expect(fetch.mock.calls.at(-1)![2].after).not.toBeNull()
    expect(speedTable(wrapper)).toBe(before)
    wrapper.unmount()
  })
})
