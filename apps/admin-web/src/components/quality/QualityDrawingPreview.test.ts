import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import type { Outcome } from '@/api/quality'
import QualityDrawingPreview from '@/components/quality/QualityDrawingPreview.vue'
import type { DrawingPreviewRef, DrawingSampleStatus } from '@/lib/quality-card'

// 绘画预览交互：默认只有状态条；悬停、聚焦或点按才按需挂载同源 PNG；
// 关闭、离开或切换证据时立刻卸载；预览引用不合法时不加载任何图片。

function status(sampleId: string, outcome: Outcome): DrawingSampleStatus {
  return { sampleId, outcome, completed: true }
}

const SAMPLES: DrawingSampleStatus[] = [
  status('HtmlDrawing-1', 'insufficient_evidence'),
  status('HtmlDrawing-2', 'failed'),
]

const PREVIEW: DrawingPreviewRef = { jobId: 'job-1', round: 2, sampleId: 'HtmlDrawing-1' }

function mountPreview(overrides: Partial<InstanceType<typeof QualityDrawingPreview>['$props']> = {}) {
  return mount(QualityDrawingPreview, {
    props: { round: 2, samples: SAMPLES, preview: PREVIEW, ...overrides },
  })
}

describe('HTML 绘画静态预览', () => {
  it('默认只显示状态条和样本状态，不挂载图片', () => {
    const wrapper = mountPreview()
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="drawing-status-toggle"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('第 2 轮')
    expect(wrapper.text()).toContain('样本 2 个')
    expect(wrapper.text()).toContain('待复核 1')
    expect(wrapper.text()).toContain('未通过 1')
    expect(wrapper.find('[data-testid="drawing-no-preview"]').exists()).toBe(false)
  })

  it('悬停时挂载图片，移开后卸载；地址只用任务、轮次与样本 ID 构造', async () => {
    const wrapper = mountPreview()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('pointerenter')
    const image = wrapper.get('[data-testid="drawing-preview-image"]')
    expect(image.attributes('src')).toBe(
      '/api/v1/quality/jobs/job-1/drawing-preview?round=2&sample_id=HtmlDrawing-1',
    )
    expect(image.attributes('alt')).toContain('静态预览')
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('pointerleave')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)
  })

  it('键盘聚焦可打开，失焦关闭', async () => {
    const wrapper = mountPreview()
    const toggle = wrapper.get('[data-testid="drawing-status-toggle"]')
    await toggle.trigger('focus')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(true)
    await toggle.trigger('blur')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)
  })

  it('触屏点按固定展开；再次点按或 Esc 关闭', async () => {
    const wrapper = mountPreview()
    const toggle = wrapper.get('[data-testid="drawing-status-toggle"]')
    await toggle.trigger('click')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(true)
    // 点按后固定的预览不因指针离开而消失。
    await toggle.trigger('pointerleave')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(true)
    await toggle.trigger('click')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)

    await toggle.trigger('click')
    await toggle.trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)
  })

  it('图片加载失败时给出说明，不保留损坏的图', async () => {
    const wrapper = mountPreview()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('focus')
    await wrapper.get('[data-testid="drawing-preview-image"]').trigger('error')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="drawing-preview-error"]').text()).toContain('静态预览不可用')
  })

  it('没有预览引用时只显示状态条，并说明当前证据没有静态预览', () => {
    const wrapper = mountPreview({ preview: null })
    expect(wrapper.find('[data-testid="drawing-status-toggle"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="drawing-status-bar"]').exists()).toBe(true)
    expect(wrapper.get('[data-testid="drawing-no-preview"]').text()).toContain('没有静态预览')
  })

  it('预览引用不合法时不挂载图片，也不允许打开', async () => {
    const wrapper = mountPreview({
      preview: { jobId: 'job-1', round: 2, sampleId: 'Html Drawing 1' },
    })
    expect(wrapper.find('[data-testid="drawing-status-toggle"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)
    expect(wrapper.get('[data-testid="drawing-invalid-preview"]').text()).toContain('预览引用无效')
  })

  it('切换证据或轮次会关闭并卸载旧图', async () => {
    const wrapper = mountPreview()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('click')
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(true)
    await wrapper.setProps({ preview: { jobId: 'job-2', round: 3, sampleId: 'HtmlDrawing-1' } })
    expect(wrapper.find('[data-testid="drawing-preview-image"]').exists()).toBe(false)
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('focus')
    expect(wrapper.get('[data-testid="drawing-preview-image"]').attributes('src')).toContain(
      '/jobs/job-2/drawing-preview?round=3',
    )
  })
})
