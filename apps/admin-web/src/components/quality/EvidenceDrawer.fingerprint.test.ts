import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import EvidenceDrawer from '@/components/quality/EvidenceDrawer.vue'
import type { VisibleEvidenceItem } from '@/api/quality'
import { fingerprintItem, hex, sampleId } from '@/lib/quality-fingerprint-fixtures'

// 抽屉 DOM：指纹附录只在合约完全一致时出现；校验失败时测项状态仍显示，
// 其余测项与轮次不受影响。内容全部走 Vue 文本转义。

async function open(item: VisibleEvidenceItem) {
  const wrapper = mount(EvidenceDrawer, { props: { item, lineName: '线路 A' }, attachTo: document.body })
  await flushPromises()
  return wrapper
}

function drawerText(): string {
  return document.body.textContent ?? ''
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('证据抽屉：指纹附录', () => {
  it('合约一致时在原测项内显示型号、排名、实际三条样本与人工核对说明', async () => {
    const wrapper = await open(fingerprintItem())
    const section = document.body.querySelector('[data-testid="fingerprint-evidence"]')
    expect(section).not.toBeNull()

    const text = section!.textContent ?? ''
    expect(text).toContain('指纹排名（仅供参考）')
    expect(text).toContain('canonical')
    expect(text).toContain('第 2 位')
    expect(text).toContain('0.123457')
    expect(text).toContain('距离/排序，非置信度')
    expect(text).toContain('非准确率')
    expect(text).toContain('—')
    expect(text).toContain('模型验真仍待人工核对，排名不确认真实型号，不授予入库资格')
    expect(text).toContain('lmfpd-strict-three-59ce13d-v1')
    expect(text).toContain('lmfpd-challenge-59ce13d-v1')
    expect(text).toContain('bank-v1')
    expect(text).toContain('a'.repeat(64))
    expect(text).toContain('b'.repeat(64))

    const items = Array.from(document.body.querySelectorAll('[data-testid="fingerprint-samples"] li'))
    expect(items).toHaveLength(3)
    expect(items[0]!.textContent).toContain('样本 1')
    expect(items[0]!.textContent).toContain(sampleId(1))
    expect(items[2]!.textContent).toContain(sampleId(3))
    // 窄屏：长值允许换行，不撑出横向滚动。
    expect(section!.querySelectorAll('dd.break-all').length).toBeGreaterThan(0)
    expect(items[0]!.classList.contains('break-all')).toBe(true)
    // 测项状态与原因仍照常显示。
    expect(drawerText()).toContain('证据不足')
    expect(drawerText()).toContain('只有排名候选')
    // 本片不签发入库资格。
    expect(drawerText()).toContain('否（本片不签发；不会自动入库）')

    wrapper.unmount()
  })

  it('概率存在时显示百分数并标明不是准确率', async () => {
    const wrapper = await open(
      fingerprintItem((d) => {
        d.evidence.checks[0].statistics.fingerprint.candidates[0].probability = 0.25
      }),
    )
    const text = document.body.querySelector('[data-testid="fingerprint-evidence"]')!.textContent!
    expect(text).toContain('25%')
    expect(text).toContain('概率不是准确率')
    wrapper.unmount()
  })

  it('旧 DTO 没有附录：不出现指纹区，其余照旧', async () => {
    const wrapper = await open(
      fingerprintItem((d) => delete d.evidence.checks[0].statistics.fingerprint),
    )
    expect(document.body.querySelector('[data-testid="fingerprint-evidence"]')).toBeNull()
    expect(drawerText()).not.toContain('指纹排名')
    expect(drawerText()).toContain('只有排名候选')
    expect(drawerText()).toContain('查看样本明细（3）')
    wrapper.unmount()
  })

  it.each([
    ['样本号重复', (d: any) => (d.evidence.checks[0].statistics.fingerprint.sample_ids[2] = sampleId(1))],
    ['漏样本', (d: any) => d.evidence.checks[0].samples.pop()],
    ['错版本', (d: any) => (d.evidence.checks[0].sample_bank_version = 'other')],
    ['坏分值', (d: any) => (d.evidence.checks[0].statistics.fingerprint.candidates[0].score = 'secret')],
    ['错线路', (d: any) => (d.evidence.checks[0].statistics.fingerprint.binding.line_id = 'other')],
    ['未知字段', (d: any) => (d.evidence.checks[0].statistics.fingerprint.raw_text = 'sensitive')],
    ['协议夹具来源', (d: any) => {
      d.source = 'protocol_fixture'
      d.evidence.source = 'protocol_fixture'
      d.snapshot.source = 'protocol_fixture'
    }],
    ['模拟来源', (d: any) => {
      d.source = 'simulation'
      d.evidence.source = 'simulation'
      d.snapshot.source = 'simulation'
    }],
  ])('校验失败（%s）：不显示排名，也不泄露附录内容，样本明细仍可看', async (_name, mutate) => {
    const wrapper = await open(fingerprintItem(mutate))
    expect(document.body.querySelector('[data-testid="fingerprint-evidence"]')).toBeNull()
    expect(drawerText()).not.toContain('指纹排名')
    expect(drawerText()).not.toContain('第 2 位')
    expect(drawerText()).not.toContain('sensitive')
    expect(drawerText()).toContain('只有排名候选')
    wrapper.unmount()
  })

  it('隐藏证据行仍走原有的无可展示证据分支，不显示任何排名', async () => {
    const hidden = {
      id: 2,
      job_id: 'j-hidden',
      line_id: 'l-hidden',
      round: 1,
      source: null,
      outcome: 'insufficient_evidence',
      snapshot: null,
      evidence: null,
      recorded_at: '2026-12-01T10:05:00Z',
    } as const
    const wrapper = mount(EvidenceDrawer, { props: { item: hidden, lineName: null }, attachTo: document.body })
    await flushPromises()
    expect(drawerText()).toContain('没有可展示的证据')
    expect(document.body.querySelector('[data-testid="fingerprint-evidence"]')).toBeNull()
    wrapper.unmount()
  })

  it('内容按文本转义：型号里的标签不会变成 DOM', async () => {
    const wrapper = await open(
      fingerprintItem((d) => {
        d.snapshot.binding.expected_model = '<img src=x onerror=alert(1)>'
        d.evidence.binding.expected_model = '<img src=x onerror=alert(1)>'
        d.evidence.checks[0].statistics.fingerprint.binding.expected_model = '<img src=x onerror=alert(1)>'
        d.evidence.checks[0].statistics.fingerprint.candidates[0].model = '<img src=x onerror=alert(1)>'
      }),
    )
    expect(document.body.querySelector('img')).toBeNull()
    expect(document.body.querySelector('[data-testid="fingerprint-evidence"]')!.textContent).toContain(
      '<img src=x onerror=alert(1)>',
    )
    wrapper.unmount()
  })

  it('样本摘要只显示缩写，完整值留在 title', async () => {
    const wrapper = await open(fingerprintItem())
    const row = document.body.querySelector('[data-testid="fingerprint-samples"] li')!
    expect(row.textContent).toContain(hex(100).slice(0, 12))
    expect(row.textContent).not.toContain(hex(100))
    wrapper.unmount()
  })
})
