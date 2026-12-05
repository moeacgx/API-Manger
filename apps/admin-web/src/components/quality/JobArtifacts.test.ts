import { flushPromises, mount } from '@vue/test-utils'
import { describe, expect, it, vi } from 'vitest'
import type {
  ArtifactItem,
  ArtifactList,
  Operation,
  PlanDetail,
  PlanSpec,
  PublicTargetSnapshot,
  QualityApi,
  QualityJob,
} from '@/api/quality'
import { parseArtifactList, QualityApiError } from '@/api/quality'
import QualityPage from '@/components/quality/QualityPage.vue'
import { useQuality } from '@/composables/useQuality'

const REF = `qa-${'c'.repeat(64)}`
const SHA = 'd'.repeat(64)

function spec(): PlanSpec {
  return {
    name: '作品方案',
    enabled: true,
    selections: [
      {
        line_id: 'l1',
        group_id: 'g1',
        checks: [
          { kind: 'html_drawing', required: true, samples: 1, minimum_samples: 1 },
          { kind: 'image_generation', required: false, samples: 1, minimum_samples: 1 },
        ],
      },
    ],
    rounds: 2,
    interval_seconds: 60,
    minimum_observation_seconds: 0,
    sample_observation_ms: 0,
    periodic_seconds: null,
    maximum_concurrency: 1,
    round_requests: 8,
    round_timeout_seconds: 10,
    request_timeout_seconds: 3,
    line_budget: { requests: 30, tokens: 100000, cost_micros_cny: 300000 },
    plan_budget: { requests: 300, tokens: 1000000, cost_micros_cny: 3000000 },
    cache_policy: null,
  }
}

function detail(key: string): PlanDetail {
  return {
    key,
    version: 2,
    spec: { ...spec(), name: `方案 ${key}` },
    reserved: { requests: 0, tokens: 0, cost_micros_cny: 0 },
  }
}

const SNAPSHOT: PublicTargetSnapshot = {
  binding: {
    line_id: 'l1',
    group_id: 'g1',
    request_model: 'GPT X',
    expected_model: 'gpt-x',
    mapping_version: 'm1',
  },
  source: 'authorized_trial',
  registration_version: 1,
  expires_at: '2026-12-31T00:00:00Z',
}

function job(overrides: Partial<QualityJob> = {}): QualityJob {
  return {
    id: 'j1',
    plan_key: 'p1',
    plan_version: 2,
    line_id: 'l1',
    round: 3,
    status: 'completed',
    reason: 'rounds_completed',
    fence: 4,
    snapshot: SNAPSHOT,
    reserved: { requests: 2, tokens: 8192, cost_micros_cny: 20 },
    ...overrides,
  }
}

function operation(jobs: QualityJob[]): Operation {
  return { id: 'op1', type: 'formal_quality', items: jobs }
}

function artifactList(jobId = 'j1'): ArtifactList {
  return parseArtifactList(
    {
      items: [
        {
          job_id: jobId,
          round: 1,
          sample_id: 'HtmlDrawing-1',
          state: 'manual_review_required',
          expires_at: '2026-12-08T00:00:00Z',
          qualifies_for_intake: false,
          reference: REF,
          sha256: SHA,
          media_type: 'text/html',
          width: null,
          height: null,
          rule_version: 'scene-review-v1',
          sample_bank_version: 'html-scene-v1',
          check_version: '1',
        },
        {
          job_id: jobId,
          round: 1,
          sample_id: 'ImageGeneration-1',
          state: 'manual_review_required',
          expires_at: '2026-12-08T00:00:00Z',
          qualifies_for_intake: false,
          reference: `qa-${'e'.repeat(64)}`,
          sha256: 'f'.repeat(64),
          media_type: 'image/png',
          width: 512,
          height: 384,
          rule_version: 'scene-review-v1',
          sample_bank_version: 'image-scene-v1',
          check_version: '1',
        },
        {
          job_id: jobId,
          round: 2,
          sample_id: 'HtmlDrawing-1',
          state: 'expired',
          expires_at: '2026-12-01T00:00:00Z',
          qualifies_for_intake: false,
        },
        {
          job_id: jobId,
          round: 2,
          sample_id: 'ImageGeneration-1',
          state: 'unavailable',
          expires_at: '2026-12-08T00:00:00Z',
          qualifies_for_intake: false,
        },
        {
          job_id: jobId,
          round: 2,
          sample_id: 'ImageGeneration-2',
          state: 'manual_review_required',
          expires_at: '2026-12-08T00:00:00Z',
          qualifies_for_intake: false,
          reference: 'https://evil.example/a.png',
          sha256: SHA,
          media_type: 'image/png',
        },
      ],
    },
    jobId,
  )
}

function makeApi(overrides: Partial<Record<keyof QualityApi, ReturnType<typeof vi.fn>>> = {}) {
  const op = operation([job()])
  return {
    fetchPlans: vi.fn().mockResolvedValue({
      items: [{ key: 'p1', version: 2 }],
      next_after: 'p1',
      limit: 100,
    }),
    fetchPlan: vi.fn((key: string) => Promise.resolve(detail(key))),
    savePlan: vi.fn(),
    enqueuePlan: vi.fn().mockResolvedValue(op),
    fetchOperation: vi.fn().mockResolvedValue(op),
    fetchJob: vi.fn(),
    cancelJob: vi.fn(),
    fetchEvidence: vi.fn().mockResolvedValue({ items: [], next_after: null, limit: 50 }),
    fetchCandidate: vi.fn(),
    fetchArtifacts: vi.fn().mockResolvedValue(artifactList()),
    downloadArtifact: vi.fn(),
    ...overrides,
  }
}

async function settle() {
  await flushPromises()
  await flushPromises()
}

async function openJob(wrapper: ReturnType<typeof mount>) {
  // 手动执行与回执在次级「方案与执行」页签里，默认首屏是证据与结果。
  const plansTab = wrapper
    .findAll('[role="tab"]')
    .find((tab) => tab.text().includes('方案与执行'))
  await plansTab!.trigger('mousedown')
  await settle()
  await wrapper
    .findAll('button')
    .find((button) => button.text().trim() === '手动执行')!
    .trigger('click')
  await settle()
  await wrapper
    .find('[data-testid="execution-table"] tbody tr button[aria-expanded]')
    .trigger('click')
  await settle()
}

function mountPage(api: ReturnType<typeof makeApi>, saveFile = vi.fn()) {
  const wrapper = mount(QualityPage, {
    props: { api: api as unknown as QualityApi, saveFile },
    attachTo: document.body,
  })
  return { wrapper, saveFile }
}

describe('任务作品面板', () => {
  it('展示类别、尺寸/版本、轮次与三种服务端状态；异常引用被拒绝且没有下载入口', async () => {
    const api = makeApi()
    const { wrapper } = mountPage(api)
    await settle()
    await openJob(wrapper)

    // 展开时不自动请求；点击后才读取。
    expect(api.fetchArtifacts).not.toHaveBeenCalled()
    await wrapper
      .find('[data-testid="job-artifacts"]')
      .findAll('button')
      .find((button) => button.text().trim() === '查看作品')!
      .trigger('click')
    await settle()
    expect(api.fetchArtifacts).toHaveBeenCalledWith('j1', expect.anything())

    const panel = wrapper.find('[data-testid="job-artifacts"]')
    const items = panel.findAll('[data-testid="artifact-item"]')
    expect(items).toHaveLength(4)
    expect(items[0]!.text()).toContain('HTML 绘画')
    expect(items[0]!.text()).toContain('第 1 轮')
    expect(items[0]!.text()).toContain('待人工复核')
    expect(items[0]!.text()).toContain('d'.repeat(64))
    expect(items[0]!.text()).toContain('scene-review-v1')
    expect(items[1]!.text()).toContain('生图')
    expect(items[1]!.text()).toContain('512 × 384 px')
    expect(items[2]!.text()).toContain('已过期（正文已清除）')
    expect(items[3]!.text()).toContain('暂不可用（尚未存储）')
    // 过期/不可用没有下载入口。
    expect(items[2]!.findAll('button')).toHaveLength(0)
    expect(items[3]!.findAll('button')).toHaveLength(0)

    const rejected = panel.find('[data-testid="artifact-rejected"]')
    expect(rejected.text()).toContain('作品引用格式异常，已拒绝并禁用下载')
    expect(rejected.text()).not.toContain('evil.example')

    // 没有评分/通过/入库操作，状态不被说成已通过或可入库。
    const text = panel.text()
    expect(text).toContain('没有受信的服务端评分合同')
    expect(text).not.toContain('可入库资格')
    expect(panel.findAll('button').map((button) => button.text().trim())).not.toContain('通过')
    // 内容绝不内嵌：没有 iframe / img / object / embed / 外链。
    expect(panel.find('iframe, img, object, embed, a[href]').exists()).toBe(false)

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('下载只经授权接口，并把 Blob 交给浏览器保存；不渲染内容', async () => {
    const blob = new Blob(['<script>alert(1)</script>'])
    const api = makeApi({
      downloadArtifact: vi.fn().mockResolvedValue({ blob, filename: 'artifact.html' }),
    })
    const { wrapper, saveFile } = mountPage(api)
    await settle()
    await openJob(wrapper)
    await wrapper
      .find('[data-testid="job-artifacts"]')
      .findAll('button')
      .find((button) => button.text().trim() === '查看作品')!
      .trigger('click')
    await settle()

    const first = wrapper.findAll('[data-testid="artifact-item"]')[0]!
    await first
      .findAll('button')
      .find((button) => button.text().includes('下载'))!
      .trigger('click')
    await settle()

    expect(api.downloadArtifact).toHaveBeenCalledTimes(1)
    expect(api.downloadArtifact.mock.calls[0]![0]).toBe('j1')
    expect((api.downloadArtifact.mock.calls[0]![1] as ArtifactItem).reference).toBe(REF)
    expect(saveFile).toHaveBeenCalledWith({ blob, filename: 'artifact.html' })
    const text = wrapper.find('[data-testid="job-artifacts"]').text()
    expect(text).toContain('已交给浏览器下载；仍待人工复核')
    expect(text).not.toContain('alert(1)')
    expect(document.body.innerHTML).not.toContain('alert(1)')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('下载失败显示原因且不保存；403/404 不会变成已保存', async () => {
    const api = makeApi({
      downloadArtifact: vi.fn().mockRejectedValue(new QualityApiError('not_found', 404)),
    })
    const { wrapper, saveFile } = mountPage(api)
    await settle()
    await openJob(wrapper)
    await wrapper
      .find('[data-testid="job-artifacts"]')
      .findAll('button')
      .find((button) => button.text().trim() === '查看作品')!
      .trigger('click')
    await settle()
    await wrapper
      .findAll('[data-testid="artifact-item"]')[0]!
      .findAll('button')
      .find((button) => button.text().includes('下载'))!
      .trigger('click')
    await settle()

    expect(saveFile).not.toHaveBeenCalled()
    expect(wrapper.find('[data-testid="job-artifacts"]').text()).toContain('方案或任务不存在')
    expect(wrapper.find('[data-testid="job-artifacts"]').text()).not.toContain('已交给浏览器下载')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('没有作品时是可辨认的空态；读取失败显示服务端状态并可重试', async () => {
    const api = makeApi({
      fetchArtifacts: vi
        .fn()
        .mockResolvedValueOnce({ items: [], rejected: [] })
        .mockRejectedValueOnce(new QualityApiError('forbidden', 403)),
    })
    const { wrapper } = mountPage(api)
    await settle()
    await openJob(wrapper)
    const load = () =>
      wrapper
        .find('[data-testid="job-artifacts"]')
        .findAll('button')
        .find((button) => ['查看作品', '重新读取'].includes(button.text().trim()))!
    await load().trigger('click')
    await settle()
    expect(wrapper.find('[data-testid="artifacts-empty"]').text()).toContain('这个任务没有作品')
    expect(wrapper.find('[data-testid="artifacts-empty"]').text()).toContain('不代表通过')

    await load().trigger('click')
    await settle()
    expect(wrapper.find('[data-testid="job-artifacts"]').text()).toContain('没有执行这个操作的权限')

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('没有快照的任务不发起读取', async () => {
    const op = operation([job({ snapshot: null, status: 'blocked', reason: 'target_not_registered' })])
    const api = makeApi({
      enqueuePlan: vi.fn().mockResolvedValue(op),
      fetchOperation: vi.fn().mockResolvedValue(op),
    })
    const { wrapper } = mountPage(api)
    await settle()
    await openJob(wrapper)
    const panel = wrapper.find('[data-testid="job-artifacts"]')
    expect(panel.text()).toContain('服务端不会为这个任务提供作品')
    expect(panel.findAll('button')).toHaveLength(0)
    expect(api.fetchArtifacts).not.toHaveBeenCalled()

    wrapper.unmount()
    document.body.innerHTML = ''
  })

  it('状态机：方案切换后，旧任务迟到的作品响应被丢弃，不进入状态', async () => {
    let resolveOld: (value: ArtifactList) => void = () => {}
    const old = new Promise<ArtifactList>((resolve) => {
      resolveOld = resolve
    })
    const api = makeApi({
      fetchPlans: vi.fn().mockResolvedValue({
        items: [
          { key: 'p1', version: 2 },
          { key: 'p2', version: 2 },
        ],
        next_after: 'p2',
        limit: 100,
      }),
      fetchArtifacts: vi.fn().mockReturnValue(old),
    })
    const quality = useQuality({ api: api as unknown as QualityApi, autoLoad: false })
    await quality.loadPlans(true)
    await settle()
    const pending = quality.loadArtifacts('j1')
    expect(quality.artifacts.value['j1']!.phase).toBe('loading')

    await quality.selectPlan('p2')
    expect(quality.artifacts.value).toEqual({})
    resolveOld(artifactList())
    await pending
    await settle()
    expect(quality.artifacts.value).toEqual({})

    // 退出/卸载后同样不再写入。
    const late = new Promise<ArtifactList>((resolve) => {
      resolveOld = resolve
    })
    api.fetchArtifacts.mockReturnValue(late)
    const second = quality.loadArtifacts('j9')
    quality.stop()
    resolveOld(artifactList('j9'))
    await second
    expect(quality.artifacts.value['j9']?.list ?? null).toBeNull()
  })

  it('状态机：同一任务连续读取时只采用最新一次的响应', async () => {
    const resolvers: ((value: ArtifactList) => void)[] = []
    const api = makeApi({
      fetchArtifacts: vi.fn(
        () =>
          new Promise<ArtifactList>((resolve) => {
            resolvers.push(resolve)
          }),
      ),
    })
    const quality = useQuality({ api: api as unknown as QualityApi, autoLoad: false })
    const first = quality.loadArtifacts('j1')
    const second = quality.loadArtifacts('j1')
    resolvers[1]!({ items: [], rejected: [] })
    await second
    resolvers[0]!(artifactList())
    await first
    expect(quality.artifacts.value['j1']!.list?.items).toEqual([])
    quality.stop()
  })

  it('切走再切回方案：旧的作品清单不会残留', async () => {
    const api = makeApi({
      fetchPlans: vi.fn().mockResolvedValue({
        items: [
          { key: 'p1', version: 2 },
          { key: 'p2', version: 2 },
        ],
        next_after: 'p2',
        limit: 100,
      }),
    })
    const { wrapper } = mountPage(api)
    await settle()
    await openJob(wrapper)
    await wrapper
      .find('[data-testid="job-artifacts"]')
      .findAll('button')
      .find((button) => button.text().trim() === '查看作品')!
      .trigger('click')
    await settle()
    expect(wrapper.findAll('[data-testid="artifact-item"]').length).toBeGreaterThan(0)

    const pick = (key: string) =>
      wrapper.findAll('ul button').find((button) => button.text().includes(key))!
    await pick('p2').trigger('click')
    await settle()
    await pick('p1').trigger('click')
    await settle()
    // 面板和展开状态仍在，但清单必须回到“尚未读取”，不能残留旧方案时读到的作品。
    const panel = wrapper.find('[data-testid="job-artifacts"]')
    expect(panel.exists()).toBe(true)
    expect(wrapper.find('[data-testid="artifact-item"]').exists()).toBe(false)
    expect(panel.text()).toContain('尚未读取')

    wrapper.unmount()
    document.body.innerHTML = ''
  })
})
