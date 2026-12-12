import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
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

// 浮层经 Portal 渲染到 body，不在卡片内：用文档级查询。
const image = () => document.body.querySelector('[data-testid="drawing-preview-image"]')
const popup = () => document.body.querySelector('[data-testid="drawing-preview"]')
const wait = (ms = 0) => new Promise((resolve) => setTimeout(resolve, ms))
/** 不固定时移开会稍作延迟再收起，给光标移入浮层留余量。 */
const afterHideDelay = () => wait(160)

const mounted: ReturnType<typeof mount>[] = []

// 先卸载再清 body：Portal 里的浮层由 Vue 自己拆除，避免清 DOM 后留下悬空更新。
afterEach(() => {
  for (const wrapper of mounted.splice(0)) wrapper.unmount()
  document.body.innerHTML = ''
})

function mountPreview(overrides: Partial<InstanceType<typeof QualityDrawingPreview>['$props']> = {}) {
  const wrapper = mount(QualityDrawingPreview, {
    props: { round: 2, samples: SAMPLES, preview: PREVIEW, ...overrides },
    attachTo: document.body,
  })
  mounted.push(wrapper)
  return wrapper
}

function pointer(el: Element, type: string, pointerType = 'mouse') {
  el.dispatchEvent(new PointerEvent(type, { pointerType, bubbles: true }))
}

describe('HTML 绘画静态预览', () => {
  it('默认只显示状态条和样本状态，不挂载图片，也没有整段说明', () => {
    const wrapper = mountPreview()
    expect(image()).toBeNull()
    expect(popup()).toBeNull()
    expect(wrapper.find('[data-testid="drawing-status-toggle"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('第 2 轮')
    expect(wrapper.text()).toContain('样本 2 个')
    expect(wrapper.text()).toContain('待复核 1')
    expect(wrapper.text()).toContain('未通过 1')
    expect(wrapper.find('[data-testid="drawing-no-preview"]').exists()).toBe(false)
  })

  it('悬停时在浮层挂载图片，移开后卸载；地址只用任务、轮次与样本 ID 构造', async () => {
    const wrapper = mountPreview()
    const toggle = wrapper.get('[data-testid="drawing-status-toggle"]')
    pointer(toggle.element, 'pointerenter')
    await wait()
    const img = image()!
    expect(img.getAttribute('src')).toBe(
      '/api/v1/quality/jobs/job-1/drawing-preview?round=2&sample_id=HtmlDrawing-1',
    )
    expect(img.getAttribute('alt')).toContain('静态预览')
    // 浮层不在卡片里，不挤动卡片布局。
    expect(wrapper.element.contains(img)).toBe(false)
    pointer(toggle.element, 'pointerleave')
    await afterHideDelay()
    expect(image()).toBeNull()
  })

  it('光标移入浮层时不收起，离开浮层才收起', async () => {
    const wrapper = mountPreview()
    const toggle = wrapper.get('[data-testid="drawing-status-toggle"]')
    pointer(toggle.element, 'pointerenter')
    await wait()
    pointer(toggle.element, 'pointerleave')
    pointer(popup()!, 'pointerenter')
    await afterHideDelay()
    expect(image()).not.toBeNull()
    pointer(popup()!, 'pointerleave')
    await afterHideDelay()
    expect(image()).toBeNull()
  })

  it('浮层使用视口避边定位，不再是卡片内的绝对定位', async () => {
    const wrapper = mountPreview()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('click')
    await wait()
    const content = popup()!
    expect(content.className).not.toMatch(/\babsolute\b/)
    expect(content.className).toContain('max-w-[calc(100vw-1rem)]')
    // Popper 包装层负责按视口定位（fixed/absolute 由 floating-ui 计算）。
    expect(content.closest('[data-reka-popper-content-wrapper]')).not.toBeNull()
  })

  it('键盘聚焦可打开，失焦关闭；聚焦不被浮层抢走', async () => {
    const wrapper = mountPreview()
    const toggle = wrapper.get('[data-testid="drawing-status-toggle"]')
    ;(toggle.element as HTMLElement).focus()
    await toggle.trigger('focus')
    await wait()
    expect(image()).not.toBeNull()
    expect(document.activeElement).toBe(toggle.element)
    await toggle.trigger('blur')
    await afterHideDelay()
    expect(image()).toBeNull()
  })

  it('触屏点按固定展开；指针离开不收起，再次点按或 Esc 收起', async () => {
    const wrapper = mountPreview()
    const toggle = wrapper.get('[data-testid="drawing-status-toggle"]')
    await toggle.trigger('click')
    await wait()
    expect(image()).not.toBeNull()
    pointer(toggle.element, 'pointerleave')
    await afterHideDelay()
    expect(image()).not.toBeNull()
    await toggle.trigger('click')
    await wait()
    expect(image()).toBeNull()

    await toggle.trigger('click')
    await wait()
    await toggle.trigger('keydown', { key: 'Escape' })
    await wait()
    expect(image()).toBeNull()
  })

  it('关闭按钮收起浮层', async () => {
    const wrapper = mountPreview()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('click')
    await wait()
    ;(document.body.querySelector('[data-testid="drawing-preview-close"]') as HTMLElement).click()
    await wait()
    expect(image()).toBeNull()
  })

  it('图片加载失败时给出说明，不保留损坏的图', async () => {
    const wrapper = mountPreview()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('focus')
    await wait()
    image()!.dispatchEvent(new Event('error'))
    await wait()
    expect(image()).toBeNull()
    expect(document.body.querySelector('[data-testid="drawing-preview-error"]')?.textContent).toContain(
      '静态预览不可用',
    )
  })

  it('没有预览引用时只显示状态条，并有简短释义', () => {
    const wrapper = mountPreview({ preview: null })
    expect(wrapper.find('[data-testid="drawing-status-toggle"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="drawing-status-bar"]').exists()).toBe(true)
    expect(wrapper.get('[data-testid="drawing-no-preview"]').text()).toContain('没有静态预览')
  })

  it('预览引用不合法时不挂载图片，也不允许打开', () => {
    const wrapper = mountPreview({
      preview: { jobId: 'job-1', round: 2, sampleId: 'Html Drawing 1' },
    })
    expect(wrapper.find('[data-testid="drawing-status-toggle"]').exists()).toBe(false)
    expect(image()).toBeNull()
    expect(wrapper.get('[data-testid="drawing-invalid-preview"]').text()).toContain('预览引用无效')
  })

  it('切换证据或轮次会关闭并卸载旧图', async () => {
    const wrapper = mountPreview()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('click')
    await wait()
    expect(image()).not.toBeNull()
    await wrapper.setProps({ preview: { jobId: 'job-2', round: 3, sampleId: 'HtmlDrawing-1' } })
    await wait()
    expect(image()).toBeNull()
    await wrapper.get('[data-testid="drawing-status-toggle"]').trigger('focus')
    await wait()
    expect(image()!.getAttribute('src')).toContain('/jobs/job-2/drawing-preview?round=3')
  })
})
