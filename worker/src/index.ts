export interface Env {
  B2_HOST: string
  B2_BUCKET: string
  ALLOWED_ORIGIN: string
}

const PREFIXES = ['/thumbs/', '/display/', '/reels/']
const REQUEST_HEADERS = ['Range', 'If-None-Match', 'If-Modified-Since']
const RESPONSE_HEADERS = [
  'Content-Type',
  'Content-Length',
  'Content-Range',
  'Accept-Ranges',
  'ETag',
  'Last-Modified',
]

function cors(env: Env): Record<string, string> {
  return {
    'Access-Control-Allow-Origin': env.ALLOWED_ORIGIN,
    'Access-Control-Expose-Headers': 'Content-Length, Content-Range, ETag',
  }
}

function fail(env: Env, status: number, message: string, extra?: Record<string, string>) {
  return new Response(message, {
    status,
    headers: {
      ...cors(env),
      'Cache-Control': 'no-store',
      'X-Content-Type-Options': 'nosniff',
      ...extra,
    },
  })
}

/** Only the request headers that may change which bytes come back. */
function passThrough(request: Request): Headers {
  const headers = new Headers()
  for (const name of REQUEST_HEADERS) {
    const value = request.headers.get(name)
    if (value !== null) headers.set(name, value)
  }
  return headers
}

export default {
  async fetch(request, env, ctx) {
    const { method } = request
    if (method === 'OPTIONS') {
      return new Response(null, {
        status: 204,
        headers: {
          ...cors(env),
          'Access-Control-Allow-Methods': 'GET, HEAD, OPTIONS',
          'Access-Control-Allow-Headers': REQUEST_HEADERS.join(', '),
        },
      })
    }
    if (method !== 'GET' && method !== 'HEAD') {
      return fail(env, 405, 'Method Not Allowed', { Allow: 'GET, HEAD, OPTIONS' })
    }
    if (!env.B2_HOST || !env.B2_BUCKET) {
      return fail(env, 500, 'Media proxy is not configured')
    }

    const url = new URL(request.url)
    let path: string
    try {
      path = decodeURIComponent(url.pathname)
    } catch {
      return fail(env, 400, 'Bad Request')
    }
    // Checked after decoding, so %2F and %5C cannot hide a segment.
    const traversal = path.split(/[/\\]/).some((part) => part === '.' || part === '..')
    if (traversal || !PREFIXES.some((prefix) => path.startsWith(prefix))) {
      return fail(env, 404, 'Not Found')
    }

    const head = method === 'HEAD'
    const cache = caches.default
    const cacheKey = new Request(url.origin + url.pathname, { method: 'GET' })
    // The headers let the cache answer 206 or 304. The URL stays query-free,
    // or a Range request with ?v=1 would never find the stored object.
    const cached = await cache.match(new Request(cacheKey.url, { headers: passThrough(request) }))
    if (cached) {
      const headers = new Headers(cached.headers)
      headers.set('Access-Control-Allow-Origin', env.ALLOWED_ORIGIN)
      headers.set('X-Edge-Cache', 'HIT')
      return new Response(head ? null : cached.body, { status: cached.status, headers })
    }

    const encodedPath = path.split('/').map(encodeURIComponent).join('/')
    let upstream: Response
    try {
      upstream = await fetch(
        `https://${env.B2_HOST}/file/${encodeURIComponent(env.B2_BUCKET)}${encodedPath}`,
        { method, headers: passThrough(request), redirect: 'manual' },
      )
    } catch (error) {
      console.error(JSON.stringify({ message: 'B2 fetch failed', path, error: String(error) }))
      return fail(env, 502, 'Bad Gateway')
    }

    if (upstream.status === 404) return fail(env, 404, 'Not Found')
    if (!upstream.ok && upstream.status !== 304) {
      console.error(JSON.stringify({ message: 'B2 error status', path, status: upstream.status }))
      return fail(env, 502, 'Bad Gateway')
    }

    // An allowlist, so x-bz-* and anything else B2 adds stays behind.
    const headers = new Headers(cors(env))
    for (const name of RESPONSE_HEADERS) {
      const value = upstream.headers.get(name)
      if (value !== null) headers.set(name, value)
    }
    headers.set('Cache-Control', 'public, max-age=31536000, immutable')
    headers.set('X-Content-Type-Options', 'nosniff')
    headers.set('X-Edge-Cache', 'MISS')

    const response = new Response(head ? null : upstream.body, { status: upstream.status, headers })
    if (method === 'GET' && upstream.status === 200) {
      ctx.waitUntil(cache.put(cacheKey, response.clone()))
    }
    return response
  },
} satisfies ExportedHandler<Env>
