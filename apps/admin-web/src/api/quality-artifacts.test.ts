import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  downloadArtifact,
  fetchArtifacts,
  parseArtifactList,
  QualityApiError,
} from '@/api/quality'
import { reportUnauthorized, rotateSessionEpoch, sessionEpoch } from '@/api/session-guard'

// 契约来自后端 61308f7 的 artifacts.rs / quality_http.rs。

const REF = `qa-${'a'.repeat(64)}`
const SHA = 'b'.repeat(64)

function live(overrides: Record<string, unknown> = {}) {
  return {
    job_id: 'j1',
    round: 2,
    sample_id: 'ImageGeneration-1',
    state: 'manual_review_required',
    expires_at: '2026-12-08T00:00:00Z',
    qualifies_for_intake: false,
    reference: REF,
    sha256: SHA,
    media_type: 'image/png',
    width: 640,
    height: 480,
    rule_version: 'scene-review-v1',
    sample_bank_version: 'image-scene-v1',
    check_version: '1',
    ...overrides,
  }
}

function response(
  status: number,
  body: BodyInit | null,
  headers: Record<string, string> = {},
): Response {
  return new Response(body, { status, headers })
}

const ATTACHMENT = {
  'content-type': 'application/octet-stream',
  'content-disposition': 'attachment; filename=artifact.png',
}

afterEach(() => {
  rotateSessionEpoch()
})

describe('parseArtifactList', () => {
  it('解析三种服务端状态；过期和不可用没有引用与摘要', () => {
    const list = parseArtifactList(
      {
        items: [
          live(),
          {
            job_id: 'j1',
            round: 2,
            sample_id: 'HtmlDrawing-2',
            state: 'unavailable',
            expires_at: '2026-12-08T00:00:00Z',
            qualifies_for_intake: false,
          },
          {
            job_id: 'j1',
            round: 1,
            sample_id: 'HtmlDrawing-1',
            state: 'expired',
            expires_at: '2026-12-01T00:00:00Z',
            qualifies_for_intake: false,
          },
        ],
      },
      'j1',
    )
    expect(list.rejected).toEqual([])
    expect(list.items.map((item) => [item.category, item.state, item.reference])).toEqual([
      ['image_generation', 'manual_review_required', REF],
      ['html_drawing', 'unavailable', null],
      ['html_drawing', 'expired', null],
    ])
    expect(list.items[0]).toMatchObject({ width: 640, height: 480, sample_index: 1 })
    expect(list.items.every((item) => item.qualifies_for_intake === false)).toBe(true)
  })

  it('异常引用、摘要、媒体类型和样本被拒绝，不进入可下载列表', () => {
    const list = parseArtifactList(
      {
        items: [
          live({ reference: 'https://evil.example/x' }),
          live({ sample_id: 'ImageGeneration-2', reference: `qa-${'A'.repeat(64)}` }),
          live({ sample_id: 'ImageGeneration-3', sha256: 'xyz' }),
          live({ sample_id: 'ImageGeneration-4', media_type: 'text/html' }),
          live({ sample_id: '../../etc/passwd' }),
          live({ sample_id: 'ImageGeneration-5', state: 'passed' }),
          live({ sample_id: 'ImageGeneration-6' }),
        ],
      },
      'j1',
    )
    expect(list.items).toHaveLength(1)
    expect(list.items[0]!.sample_id).toBe('ImageGeneration-6')
    expect(list.rejected.map((entry) => entry.reason).sort()).toEqual(
      ['bad_digest', 'bad_media', 'bad_reference', 'bad_reference', 'bad_sample', 'bad_state'].sort(),
    )
  })

  it('任何条目的 job_id 与请求任务不一致（越范围）整体拒绝', () => {
    expect(() => parseArtifactList({ items: [live({ job_id: 'other' })] }, 'j1')).toThrow(
      QualityApiError,
    )
  })

  it('结构不对或超过 128 条整体拒绝；尺寸异常只置空，不补 0', () => {
    expect(() => parseArtifactList(null, 'j1')).toThrow(QualityApiError)
    expect(() => parseArtifactList({ items: 'x' }, 'j1')).toThrow(QualityApiError)
    const many = Array.from({ length: 129 }, () => live())
    expect(() => parseArtifactList({ items: many }, 'j1')).toThrow(QualityApiError)
    const odd = parseArtifactList({ items: [live({ width: 0, height: 'big' })] }, 'j1')
    expect(odd.items[0]).toMatchObject({ width: null, height: null })
  })
})

describe('fetchArtifacts', () => {
  it('读取任务路径并解析', async () => {
    const mock = vi
      .fn()
      .mockResolvedValue(response(200, JSON.stringify({ items: [live()] })))
    const result = await fetchArtifacts('j1', { fetchImpl: mock as unknown as typeof fetch })
    expect((mock.mock.calls[0] as [string])[0]).toBe('/api/v1/quality/jobs/j1/artifacts')
    expect(result.items).toHaveLength(1)
  })
})

describe('downloadArtifact', () => {
  const item = { reference: REF, media_type: 'image/png' as const }

  it('同源带 cookie 下载，文件名由媒体类型决定，不取自响应', async () => {
    const mock = vi
      .fn()
      .mockResolvedValue(response(200, new Uint8Array([1, 2, 3]), ATTACHMENT))
    const file = await downloadArtifact('j1', item, { fetchImpl: mock as unknown as typeof fetch })
    const [url, init] = mock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe(`/api/v1/quality/jobs/j1/artifacts/${REF}`)
    expect(init.credentials).toBe('same-origin')
    expect(init.redirect).toBe('error')
    expect(file.filename).toBe('artifact.png')
    expect(file.blob.size).toBe(3)
    expect(Object.keys((init.headers as Record<string, string>) ?? {})).not.toContain(
      'Authorization',
    )

    const html = vi
      .fn()
      .mockResolvedValue(
        response(200, '<script>1</script>', {
          'content-type': 'application/octet-stream',
          'content-disposition': 'attachment; filename=artifact.html',
        }),
      )
    const htmlFile = await downloadArtifact(
      'j1',
      { reference: REF, media_type: 'text/html' },
      { fetchImpl: html as unknown as typeof fetch },
    )
    expect(htmlFile.filename).toBe('artifact.html')
  })

  it('异常引用不发请求', async () => {
    const mock = vi.fn()
    await expect(
      downloadArtifact(
        'j1',
        { reference: 'qa-../x', media_type: 'text/html' },
        { fetchImpl: mock as unknown as typeof fetch },
      ),
    ).rejects.toMatchObject({ kind: 'invalid' })
    expect(mock).not.toHaveBeenCalled()
  })

  it('响应不是不透明附件（可内联渲染）时拒绝', async () => {
    const bad: Record<string, string>[] = [
      { 'content-type': 'text/html', 'content-disposition': 'attachment' },
      { 'content-type': 'application/octet-stream' },
      { 'content-type': 'application/octet-stream', 'content-disposition': 'inline' },
    ]
    for (const headers of bad) {
      const mock = vi.fn().mockResolvedValue(response(200, 'x', headers))
      await expect(
        downloadArtifact('j1', item, { fetchImpl: mock as unknown as typeof fetch }),
      ).rejects.toMatchObject({ kind: 'invalid_response' })
    }
  })

  it('空正文或超过 4 MiB 拒绝', async () => {
    const empty = vi.fn().mockResolvedValue(response(200, new Uint8Array(0), ATTACHMENT))
    await expect(
      downloadArtifact('j1', item, { fetchImpl: empty as unknown as typeof fetch }),
    ).rejects.toMatchObject({ kind: 'invalid_response' })
    const huge = vi
      .fn()
      .mockResolvedValue(response(200, new Uint8Array(4 * 1024 * 1024 + 1), ATTACHMENT))
    await expect(
      downloadArtifact('j1', item, { fetchImpl: huge as unknown as typeof fetch }),
    ).rejects.toMatchObject({ kind: 'invalid_response' })
  })

  it('404/403/503 映射为对应错误；401 结束当前会话代际', async () => {
    for (const [status, kind] of [
      [404, 'not_found'],
      [403, 'forbidden'],
      [503, 'unavailable'],
    ] as const) {
      const mock = vi
        .fn()
        .mockResolvedValue(response(status, JSON.stringify({ error: { message: 'x' } })))
      await expect(
        downloadArtifact('j1', item, { fetchImpl: mock as unknown as typeof fetch }),
      ).rejects.toMatchObject({ kind })
    }
    const before = sessionEpoch()
    const unauthorized = vi.fn().mockResolvedValue(response(401, '{}'))
    await expect(
      downloadArtifact('j1', item, { fetchImpl: unauthorized as unknown as typeof fetch }),
    ).rejects.toMatchObject({ kind: 'unauthorized' })
    expect(sessionEpoch()).toBe(before + 1)
  })

  it('会话代际在响应返回前结束：晚到响应被丢弃', async () => {
    let release: (value: Response) => void = () => {}
    const pending = new Promise<Response>((resolve) => {
      release = resolve
    })
    const mock = vi.fn().mockReturnValue(pending)
    const promise = downloadArtifact('j1', item, { fetchImpl: mock as unknown as typeof fetch })
    rotateSessionEpoch()
    release(response(200, new Uint8Array([1]), ATTACHMENT))
    await expect(promise).rejects.toMatchObject({ kind: 'cancelled' })
    // 旧代际的 401 不会影响新会话。
    expect(reportUnauthorized(sessionEpoch() - 1)).toBe(false)
  })
})
