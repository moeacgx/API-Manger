import { describe, expect, it } from 'vitest'
import type { VisibleEvidenceItem } from '@/api/quality'
import {
  FINGERPRINT_CHALLENGE_VERSION,
  FINGERPRINT_CHECK_VERSION,
  formatFingerprintProbability,
  formatFingerprintScore,
  readFingerprint,
} from './quality-fingerprint'
import { fingerprintItem, hex, sampleId } from './quality-fingerprint-fixtures'

// 指纹附录合约：只有与可见证据的 snapshot / round / 绑定 / 测项 / 样本库版本
// 完全一致的精确字段才会被识别；其余都返回 null，且不影响其它测项。

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Draft = any

function read(item: VisibleEvidenceItem) {
  return readFingerprint(item, item.evidence.checks[0]!)
}

const NEGATIVES: [string, (d: Draft) => void][] = [
  ['错线路：指纹绑定与快照不同', (d) => (fp(d).binding.line_id = 'other')],
  ['错分组', (d) => (fp(d).binding.group_id = 'other')],
  ['错映射版本', (d) => (fp(d).binding.mapping_version = '2')],
  ['证据绑定与快照不同', (d) => (d.evidence.binding.line_id = 'other')],
  ['样本号重复', (d) => (fp(d).sample_ids[2] = fp(d).sample_ids[0])],
  ['漏样本：只有两个样本号', (d) => fp(d).sample_ids.pop()],
  ['样本号没有对应的本轮样本', (d) => d.evidence.checks[0].samples.pop()],
  ['样本未实际发出请求', (d) => (d.evidence.checks[0].samples[1].request_attempted = false)],
  ['同一样本号在本轮出现两次', (d) => d.evidence.checks[0].samples.push({ ...d.evidence.checks[0].samples[0] })],
  ['样本号前缀错误', (d) => (fp(d).sample_ids[0] = `Candy-${hex(1)}`)],
  ['样本号摘要不是 64 位小写十六进制', (d) => (fp(d).sample_ids[0] = 'ModelAuthenticity-ABC')],
  ['used_samples 不是 3', (d) => (fp(d).used_samples = 2)],
  ['测项版本与检测器版本不一致', (d) => (d.evidence.checks[0].check_version = 'other')],
  ['固定检测器版本不符', (d) => (fp(d).detector_version = 'other')],
  ['挑战版本不符', (d) => (fp(d).challenge_version = 'other')],
  ['样本库版本不符', (d) => (d.evidence.checks[0].sample_bank_version = 'other')],
  ['参考库摘要不是 64 位小写十六进制', (d) => (fp(d).reference_bank_sha256 = 'A'.repeat(64))],
  ['检测器摘要长度不对', (d) => (fp(d).reference_detector_sha256 = 'b'.repeat(63))],
  ['附录判定不是 insufficient_evidence', (d) => (fp(d).outcome = 'passed')],
  ['附录原因不是 ranked_candidates_only', (d) => (fp(d).reason = 'measured')],
  ['测项判定被改为通过', (d) => (d.evidence.checks[0].outcome = 'passed')],
  ['测项原因不是排名候选', (d) => (d.evidence.checks[0].reason = 'measured')],
  ['测项不是 model_authenticity', (d) => (d.evidence.checks[0].kind = 'candy')],
  ['候选不唯一', (d) => fp(d).candidates.push({ model: 'canonical', rank: 3, score: 1, probability: null })],
  ['候选型号不是受审 expected_model', (d) => (fp(d).candidates[0].model = 'other')],
  ['排名为 0', (d) => (fp(d).candidates[0].rank = 0)],
  ['排名超过 64', (d) => (fp(d).candidates[0].rank = 65)],
  ['排名不是整数', (d) => (fp(d).candidates[0].rank = 1.5)],
  ['坏分值：字符串', (d) => (fp(d).candidates[0].score = 'secret')],
  ['坏分值：非有限数', (d) => (fp(d).candidates[0].score = null)],
  ['概率大于 1', (d) => (fp(d).candidates[0].probability = 1.5)],
  ['概率为负', (d) => (fp(d).candidates[0].probability = -0.1)],
  ['概率为字符串', (d) => (fp(d).candidates[0].probability = '0.5')],
  ['附录出现未知字段', (d) => (fp(d).raw_text = 'sensitive')],
  ['候选出现未知字段', (d) => (fp(d).candidates[0].note = 'x')],
  ['绑定出现未知字段', (d) => (fp(d).binding.url = 'https://x.invalid')],
  ['缺少必需字段', (d) => delete fp(d).reference_version],
  ['协议夹具来源不显示排名', (d) => {
    d.source = 'protocol_fixture'
    d.evidence.source = 'protocol_fixture'
    d.snapshot.source = 'protocol_fixture'
  }],
  ['模拟来源不显示排名', (d) => {
    d.source = 'simulation'
    d.evidence.source = 'simulation'
    d.snapshot.source = 'simulation'
  }],
  ['行来源与证据来源不一致', (d) => (d.evidence.source = 'protocol_fixture')],
  ['快照来源与证据来源不一致', (d) => (d.snapshot.source = 'protocol_fixture')],
  ['证据轮次与行轮次不一致', (d) => (d.evidence.round = 3)],
  ['隐藏/范围改变：证据为空', (d) => (d.evidence = null)],
  ['隐藏/范围改变：快照为空', (d) => (d.snapshot = null)],
  ['附录不是对象', (d) => (d.evidence.checks[0].statistics.fingerprint = 'x')],
]

function fp(d: Draft): Draft {
  return d.evidence.checks[0].statistics.fingerprint
}

describe('readFingerprint：精确合约', () => {
  it('正例：返回受审型号、排名、分值与实际三条样本及其序号', () => {
    const view = read(fingerprintItem())
    expect(view).not.toBeNull()
    expect(view).toMatchObject({
      detectorVersion: FINGERPRINT_CHECK_VERSION,
      challengeVersion: FINGERPRINT_CHALLENGE_VERSION,
      referenceVersion: 'bank-v1',
      expectedModel: 'canonical',
      rank: 2,
      score: 0.123456789,
      probability: null,
    })
    expect(view!.samples.map((sample) => [sample.id, sample.position])).toEqual([
      [sampleId(1), 1],
      [sampleId(2), 2],
      [sampleId(3), 3],
    ])
    expect(view!.samples[0]!.responseSha256).toBe(hex(100))
  })

  it('正例：概率可为 0–1 的有限数，边界值合法', () => {
    for (const probability of [0, 0.5, 1]) {
      const view = read(fingerprintItem((d) => (fp(d).candidates[0].probability = probability)))
      expect(view?.probability).toBe(probability)
    }
  })

  it('正例：样本在本测项中的序号取自实际位置，而不是附录里的顺序', () => {
    const view = read(
      fingerprintItem((d) => {
        d.evidence.checks[0].samples.reverse()
      }),
    )
    expect(view!.samples.map((sample) => sample.position)).toEqual([3, 2, 1])
  })

  it('旧 DTO 没有附录：返回 null，保持旧行为', () => {
    expect(read(fingerprintItem((d) => delete d.evidence.checks[0].statistics.fingerprint))).toBeNull()
  })

  it.each(NEGATIVES)('负例：%s', (_name, mutate) => {
    const item = fingerprintItem(mutate)
    const check = item.evidence?.checks?.[0] ?? fingerprintItem().evidence.checks[0]!
    expect(readFingerprint(item, check)).toBeNull()
  })

  it('不会修改传入的证据对象', () => {
    const item = fingerprintItem()
    const before = JSON.stringify(item)
    read(item)
    expect(JSON.stringify(item)).toBe(before)
  })
})

describe('指纹数值格式', () => {
  it('分值保留 6 位有效数字，不换算成百分比', () => {
    expect(formatFingerprintScore(0.123456789)).toBe('0.123457')
    expect(formatFingerprintScore(-2)).toBe('-2')
    expect(formatFingerprintScore(0)).toBe('0')
  })

  it('概率只做百分数展示；没有概率显示 —，不补 0', () => {
    expect(formatFingerprintProbability(0.25)).toBe('25%')
    expect(formatFingerprintProbability(0)).toBe('0%')
    expect(formatFingerprintProbability(null)).toBe('—')
  })
})
