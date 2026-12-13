import type { CheckKind } from '@/api/quality'

/** A UI explanation can exist before an executable CheckKind exists. */
export type QualityTestKind = CheckKind | 'request_mapping'
export const QUALITY_TESTS: readonly {
  kind: QualityTestKind
  label: string
  description: string
  requirements: string
  blocker?: string
}[] = [
  { kind: 'availability', label: '可用性', description: '发送固定请求，核对成功响应和完整答案。', requirements: '文本请求能力、试测许可与有效报价。当前可用性检查为非流式，首字不适用。' },
  { kind: 'model_authenticity', label: '文本验真', description: '根据登记过的样本证据核对模型身份。', requirements: '文本能力、精确绑定的本地样本库、摘要、预算与许可。', blocker: '验真需受信执行器为精确绑定和方案版本启用样本库，当前快速入口无法确认这份登记。已有方案的验真记录仍可查看。' },
  { kind: 'request_mapping', label: '请求映射', description: '核对请求模型名、目标模型和协议字段的兼容映射，不作身份依据。', requirements: '正式契约尚无独立请求映射测项。', blocker: '独立请求映射尚未接入执行契约，当前只能查看说明，不会用可用性结果冒充映射通过。' },
  { kind: 'veridrop', label: 'Veridrop', description: '读取安全评估的独立分数与证据。', requirements: '正式安全接口及有效的 0–100 样本分数。', blocker: '正式 Veridrop 接口尚未开通，不发请求，也不计为失败。' },
  { kind: 'candy', label: '糖果', description: '固定整数算题，例如 23 − 5 + 9，只接受规范整数答案 27。', requirements: '文本能力。逐样本精确核对答案，不代表模型身份已验真。' },
  { kind: 'cache_stability', label: '缓存', description: '重复请求，检查缓存字段、命中与延迟。', requirements: '文本能力、缓存策略与多次采样。字段缺失为证据不足，不记作未命中。' },
  { kind: 'html_drawing', label: 'HTML 绘画', description: '按固定场景生成作品，查看完整性与输出时间。', requirements: '文本/HTML 能力、受信适配器、试测许可与作品存储。能力由执行器复核，外来 HTML 不在页面运行。' },
  { kind: 'image_generation', label: '生图', description: '区分第一张有效预览与最终成图。', requirements: '图片能力、受信适配器、试测许可与作品存储。没有真实 token 计数就不显示速度。' },
]
