import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'
import QualityCardSettingsDialog from '@/components/quality/QualityCardSettingsDialog.vue'
import {
  DEFAULT_CARD_CHECKS,
  DEFAULT_CARD_METRICS,
  DEFAULT_CARD_PREFERENCES,
  type CardPreferences,
} from '@/lib/quality-card'

// 列表设置：只勾选白名单键；保存才提交，取消不改，恢复默认只替换草稿。
// 未识别账号时明确说明不会持久化。

function buttonByText(text: string): HTMLButtonElement | undefined {
  return Array.from(document.querySelectorAll('button')).find(
    (button) => (button.textContent ?? '').trim() === text,
  )
}

async function click(element: Element | null | undefined) {
  expect(element).toBeTruthy()
  ;(element as HTMLElement).click()
  await nextTick()
  await flushPromises()
}

function checkboxState(id: string): string | null | undefined {
  return document.getElementById(id)?.getAttribute('aria-checked')
}

function checked(preferences: CardPreferences, kind: string): boolean {
  return (preferences.checks as readonly string[]).includes(kind)
}

async function mountDialog(overrides: { open?: boolean; preferences?: CardPreferences; owner?: string | null } = {}) {
  const wrapper = mount(QualityCardSettingsDialog, {
    props: {
      open: overrides.open ?? true,
      preferences: overrides.preferences ?? DEFAULT_CARD_PREFERENCES,
      owner: overrides.owner === undefined ? '42' : overrides.owner,
    },
    attachTo: document.body,
  })
  await nextTick()
  await flushPromises()
  return wrapper
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('模型卡片列表设置', () => {
  it('按偏好显示勾选：默认测项开、可用性与生图关', async () => {
    await mountDialog()
    expect(document.body.textContent).toContain('列表设置')
    expect(checkboxState('card-check-candy')).toBe('true')
    expect(checkboxState('card-check-availability')).toBe('false')
    expect(checkboxState('card-check-image_generation')).toBe('false')
    expect(checkboxState('card-metric-requests')).toBe('true')
    expect(checkboxState('card-metric-last_seen')).toBe('false')
  })

  it('保存只提交白名单里的键', async () => {
    const wrapper = await mountDialog()
    await click(document.getElementById('card-check-availability'))
    await click(document.getElementById('card-metric-last_seen'))
    await click(buttonByText('保存'))

    const saves = wrapper.emitted('save')
    expect(saves).toHaveLength(1)
    const saved = saves![0]![0] as CardPreferences
    expect(checked(saved, 'availability')).toBe(true)
    expect(saved.metrics).toContain('last_seen')
    expect(Object.keys(saved).sort()).toEqual(['checks', 'metrics'])
  })

  it('取消只关闭，不提交', async () => {
    const wrapper = await mountDialog()
    await click(document.getElementById('card-check-availability'))
    await click(buttonByText('取消'))
    expect(wrapper.emitted('update:open')?.at(-1)).toEqual([false])
    expect(wrapper.emitted('save')).toBeUndefined()
  })

  it('恢复默认替换当前勾选，但仍需保存', async () => {
    const wrapper = await mountDialog()
    await click(document.getElementById('card-check-candy'))
    await click(buttonByText('恢复默认'))
    expect(checkboxState('card-check-candy')).toBe('true')
    expect(wrapper.emitted('save')).toBeUndefined()

    await click(buttonByText('保存'))
    const saved = wrapper.emitted('save')![0]![0] as CardPreferences
    expect(saved).toEqual({
      checks: [...DEFAULT_CARD_CHECKS],
      metrics: [...DEFAULT_CARD_METRICS],
    })
  })

  it('再次打开时按已保存偏好重置草稿，不保留上次未保存的勾选', async () => {
    const wrapper = await mountDialog()
    await click(document.getElementById('card-check-availability'))
    expect(checkboxState('card-check-availability')).toBe('true')

    await wrapper.setProps({ open: false })
    await flushPromises()
    await wrapper.setProps({ open: true })
    await flushPromises()
    expect(checkboxState('card-check-availability')).toBe('false')
  })

  it('没有账号时明确说明不会持久化，但仍可应用当前选择', async () => {
    const wrapper = await mountDialog({ owner: null })
    expect(document.querySelector('[data-testid="settings-no-owner"]')?.textContent).toContain(
      '不会保存到浏览器',
    )
    await click(buttonByText('保存'))
    expect(wrapper.emitted('save')).toHaveLength(1)
  })

  it('存储里含未知键的偏好只显示白名单项', async () => {
    await mountDialog({
      preferences: {
        checks: ['candy', 'veridrop'],
        metrics: ['requests'],
      },
    })
    expect(checkboxState('card-check-candy')).toBe('true')
    expect(checkboxState('card-check-veridrop')).toBe('true')
    expect(checkboxState('card-check-cache_stability')).toBe('false')
    expect(checkboxState('card-check-availability')).toBe('false')
  })
})
