import { beforeEach, describe, expect, it, vi } from 'vitest'
import worker, { type Env } from './index'

const env: Env = {
  B2_HOST: 'f005.backblazeb2.com',
  B2_BUCKET: 'media-bucket',
  ALLOWED_ORIGIN: 'https://supf.in',
}
const BASE = 'https://supf-media-proxy.example.workers.dev'

const cache = { match: vi.fn(), put: vi.fn() }
const upstream = vi.fn<typeof fetch>()
let pending: Promise<unknown>[] = []
const ctx = {
  waitUntil: (p: Promise<unknown>) => void pending.push(p),
  passThroughOnException: () => {},
} as unknown as ExecutionContext

beforeEach(() => {
  vi.resetAllMocks()
  pending = []
  vi.stubGlobal('caches', { default: cache })
  vi.stubGlobal('fetch', upstream)
  upstream.mockImplementation(async () => reply(200))
})

function reply(status: number, headers: Record<string, string> = {}) {
  return new Response(status === 304 ? null : 'bytes', {
    status,
    headers: {
      'Content-Type': 'image/webp',
      'Content-Length': '5',
      ETag: '"abc"',
      'x-bz-file-id': 'secret',
      'x-bz-content-sha1': 'secret',
      'Set-Cookie': 'a=b',
      ...headers,
    },
  })
}

async function call(path: string, init?: RequestInit, bindings: Env = env) {
  const request = new Request(BASE + path, init)
  const response = await worker.fetch!(request as Parameters<NonNullable<typeof worker.fetch>>[0], bindings, ctx)
  await Promise.all(pending)
  return response
}

const sent = () => {
  const [url, init] = upstream.mock.calls[0]!
  return { url: String(url), method: init?.method, headers: new Headers(init?.headers) }
}

describe('methods and paths', () => {
  it('answers OPTIONS with 204 and CORS headers', async () => {
    const res = await call('/thumbs/a.webp', { method: 'OPTIONS' })
    expect(res.status).toBe(204)
    expect(res.headers.get('Access-Control-Allow-Origin')).toBe('https://supf.in')
    expect(res.headers.get('Access-Control-Allow-Methods')).toBe('GET, HEAD, OPTIONS')
    expect(res.headers.get('Access-Control-Allow-Headers')).toBe('Range, If-None-Match, If-Modified-Since')
    expect(res.headers.get('Access-Control-Expose-Headers')).toBe('Content-Length, Content-Range, ETag')
    expect(upstream).not.toHaveBeenCalled()
  })

  it('rejects POST with 405', async () => {
    const res = await call('/thumbs/a.webp', { method: 'POST' })
    expect(res.status).toBe(405)
    expect(res.headers.get('Allow')).toBe('GET, HEAD, OPTIONS')
  })

  it.each(['/../secret', '/images/raw.jpg', '/thumbs', '/thumbs/..%2Fsecret', '/thumbs/a%5C..%5Cb', '/thumbs/%252e%252e/..%2fx'])(
    'returns 404 for %s without an upstream request',
    async (path) => {
      expect((await call(path)).status).toBe(404)
      expect(upstream).not.toHaveBeenCalled()
    },
  )

  it('returns 400 for a malformed URI', async () => {
    expect((await call('/thumbs/%E0%A4%A')).status).toBe(400)
  })

  it.each(['B2_HOST', 'B2_BUCKET'] as const)('returns 500 without %s', async (name) => {
    expect((await call('/thumbs/a.webp', undefined, { ...env, [name]: '' })).status).toBe(500)
    expect(upstream).not.toHaveBeenCalled()
  })
})

describe('upstream', () => {
  it('fetches from B2, filters headers and caches a 200', async () => {
    const res = await call('/thumbs/test.webp?v=2')
    expect(sent().url).toBe('https://f005.backblazeb2.com/file/media-bucket/thumbs/test.webp')
    expect(res.status).toBe(200)
    expect(await res.text()).toBe('bytes')
    expect(res.headers.get('x-bz-file-id')).toBeNull()
    expect(res.headers.get('x-bz-content-sha1')).toBeNull()
    expect(res.headers.get('Set-Cookie')).toBeNull()
    expect(res.headers.get('ETag')).toBe('"abc"')
    expect(res.headers.get('Cache-Control')).toBe('public, max-age=31536000, immutable')
    expect(res.headers.get('X-Content-Type-Options')).toBe('nosniff')
    expect(res.headers.get('X-Edge-Cache')).toBe('MISS')
    expect(res.headers.get('Access-Control-Allow-Origin')).toBe('https://supf.in')
    expect(cache.put).toHaveBeenCalledOnce()
    expect((cache.put.mock.calls[0]![0] as Request).url).toBe(`${BASE}/thumbs/test.webp`)
  })

  it('encodes each path segment', async () => {
    await call('/display/a%20b/%3Fx%23.webp')
    expect(sent().url).toBe('https://f005.backblazeb2.com/file/media-bucket/display/a%20b/%3Fx%23.webp')
  })

  it('forwards only Range and conditional headers', async () => {
    upstream.mockImplementation(async () => reply(206, { 'Content-Range': 'bytes 0-4/10' }))
    const res = await call('/reels/a.mp4', {
      headers: { Range: 'bytes=0-4', 'If-None-Match': '"x"', Cookie: 's=1', Authorization: 'Bearer t', Host: 'evil' },
    })
    expect([...sent().headers.keys()].sort()).toEqual(['if-none-match', 'range'])
    expect(res.status).toBe(206)
    expect(res.headers.get('Content-Range')).toBe('bytes 0-4/10')
    expect(cache.put).not.toHaveBeenCalled()
  })

  it('passes 304 through and does not cache it', async () => {
    upstream.mockImplementation(async () => reply(304))
    expect((await call('/thumbs/a.webp')).status).toBe(304)
    expect(cache.put).not.toHaveBeenCalled()
  })

  it('uses HEAD upstream for HEAD, with no body and no cache write', async () => {
    const res = await call('/thumbs/a.webp', { method: 'HEAD' })
    expect(sent().method).toBe('HEAD')
    expect(res.body).toBeNull()
    expect(cache.put).not.toHaveBeenCalled()
  })

  it.each([[404, 404], [401, 502], [416, 502], [500, 502], [302, 502]])(
    'maps upstream %i to %i without caching',
    async (from, to) => {
      upstream.mockImplementation(async () => reply(from))
      const res = await call('/thumbs/a.webp')
      expect(res.status).toBe(to)
      expect(res.headers.get('Cache-Control')).toBe('no-store')
      expect(res.headers.get('x-bz-file-id')).toBeNull()
      expect(cache.put).not.toHaveBeenCalled()
    },
  )

  it('returns 502 when B2 is unreachable', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {})
    upstream.mockRejectedValue(new Error('network'))
    expect((await call('/thumbs/a.webp')).status).toBe(502)
  })
})

describe('edge cache hits', () => {
  it('returns the cached response as a HIT', async () => {
    cache.match.mockResolvedValue(reply(200, { 'X-Edge-Cache': 'MISS' }))
    const res = await call('/thumbs/a.webp')
    expect(res.headers.get('X-Edge-Cache')).toBe('HIT')
    expect(await res.text()).toBe('bytes')
    expect(upstream).not.toHaveBeenCalled()
  })

  it('returns no body for HEAD', async () => {
    cache.match.mockResolvedValue(reply(200))
    expect((await call('/thumbs/a.webp', { method: 'HEAD' })).body).toBeNull()
  })

  it('looks up Range requests under the query-free key', async () => {
    await call('/reels/a.mp4?v=1', { headers: { Range: 'bytes=0-4' } })
    const key = cache.match.mock.calls[0]![0] as Request
    expect(key.url).toBe(`${BASE}/reels/a.mp4`)
    expect(key.headers.get('Range')).toBe('bytes=0-4')
  })
})
