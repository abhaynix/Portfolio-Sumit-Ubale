/**
 * Client for the Rust admin API (`server/`). No storage credentials exist in
 * this bundle: the server signs one URL per object and the browser PUTs to it.
 */

import type { CompressedImage, CompressorReply } from '../workers/imageCompressor.worker'

export type Visibility = 'public' | 'unlisted' | 'pin' | 'private'

export interface Album {
  id: string
  slug: string
  title: string
  category: string
  visibility: Visibility
  driveDownloadUrl: string | null
  /** Epoch seconds. */
  expiresAt: number | null
}

export interface NewAlbum {
  slug: string
  title: string
  category: string
  visibility: Visibility
  driveDownloadUrl?: string
  expiresAt?: number
  pin?: string
}

export interface AlbumChange {
  visibility?: Visibility
  pin?: string
  driveDownloadUrl?: string
  expiresInDays?: number
}

export interface DriveFolder {
  path: string
  total: number
  synced: number
  safeToDelete: boolean
  note: string
}

export interface DriveStatus {
  configured: boolean
  running: boolean
  finishedAt: number | null
  error: string | null
  imported: number
  failures: { path: string, reason: string }[]
  folders: DriveFolder[]
}

export interface Media {
  id: string
  albumSlug: string
  kind: 'image' | 'video'
  /** CDN URLs, empty for an embed. For a video the thumbnail is its poster. */
  thumbUrl: string
  displayUrl: string
  embedUrl: string | null
  bytesStored: number
  alt: string
  /** Epoch seconds. */
  createdAt: number
}

export interface StorageUse {
  usedBytes: number
  freeTierBytes: number
  warningThresholdReached: boolean
}

export interface UploadResult {
  originalBytes: number
  storedBytes: number
}

/** Thrown when the session is missing or has expired. */
export class SessionError extends Error {
  constructor(message = 'Your session has expired. Please sign in again.') {
    super(message)
    this.name = 'SessionError'
  }
}

const BASE = '/api/admin'

const IMAGE_EXTENSIONS = ['jpg', 'jpeg', 'png', 'webp', 'avif']
const VIDEO_EXTENSIONS = ['mp4', 'webm']
export const ACCEPTED_EXTENSIONS = [...IMAGE_EXTENSIONS, ...VIDEO_EXTENSIONS]
export const ACCEPT_ATTRIBUTE = ACCEPTED_EXTENSIONS.map(ext => `.${ext}`).join(',')
export const MAX_VIDEO_BYTES = 20 * 1024 * 1024
export const VIDEO_TOO_LARGE_HINT
  = 'Videos over 20 MB are not stored here. For full wedding films, upload to YouTube or Vimeo as '
    + 'unlisted and add the link below.'

/** Photos processed at once. Each one is tens of megabytes when decoded. */
const CONCURRENCY = 2

async function send(path: string, method = 'GET', body?: unknown): Promise<Response> {
  try {
    return await fetch(`${BASE}${path}`, {
      method,
      credentials: 'same-origin',
      ...(body === undefined
        ? {}
        : { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }),
    })
  }
  catch {
    throw new Error('Network error — check your connection and try again.')
  }
}

async function read<T>(response: Response): Promise<T> {
  if (response.status === 204 || (response.ok && response.headers.get('content-length') === '0')) return undefined as T
  const payload = await response.json().catch(() => null) as { error?: string } | null
  if (!response.ok || payload === null) {
    throw new Error(payload?.error ?? `Request failed (${response.status})`)
  }
  return payload as T
}

async function call<T>(path: string, method?: string, body?: unknown): Promise<T> {
  const response = await send(path, method, body)
  if (response.status === 401) throw new SessionError()
  return read<T>(response)
}

export async function login(password: string): Promise<void> {
  // Not `call`: a 401 here is a wrong password, not an expired session.
  await read(await send('/login', 'POST', { password }))
}

export async function logout(): Promise<void> {
  await call('/logout', 'POST')
}

export const listAlbums = () => call<Album[]>('/albums')
export const createAlbum = (album: NewAlbum) => call<Album>('/albums', 'POST', album)
export const updateAlbum = (id: string, change: AlbumChange) =>
  call<Album>(`/albums/${id}`, 'PATCH', change)
export const addEmbed = (albumId: string, url: string, alt: string) =>
  call<unknown>('/media/embed', 'POST', { albumId, url, alt })
export const startDriveSync = () => call<unknown>('/drive/sync', 'POST')
export const getDriveStatus = () => call<DriveStatus>('/drive/status')
export const listMedia = () => call<Media[]>('/media')
export const deleteMedia = (media: Media) => call<void>(`/media/${media.id}`, 'DELETE')
export const getStorage = () => call<StorageUse>('/storage')

// ---------------------------------------------------------------- uploads

const extensionOf = (file: File) => file.name.split('.').pop()?.toLowerCase() ?? ''

/** Why a file cannot be uploaded, or `null` if it can. */
export function rejectionReason(file: File): string | null {
  const extension = extensionOf(file)
  if (!ACCEPTED_EXTENSIONS.includes(extension)) return 'Unsupported file type'
  if (VIDEO_EXTENSIONS.includes(extension) && file.size > MAX_VIDEO_BYTES) return VIDEO_TOO_LARGE_HINT
  return null
}

function compressInWorker(worker: Worker, file: File): Promise<CompressedImage> {
  return new Promise((resolve, reject) => {
    worker.onmessage = (event: MessageEvent<CompressorReply>) => {
      if (event.data.ok) resolve(event.data.image)
      else reject(new Error(event.data.error))
    }
    worker.onerror = () => reject(new Error('Image compression stopped unexpectedly'))
    worker.postMessage(file)
  })
}

const newWorker = () =>
  new Worker(new URL('../workers/imageCompressor.worker.ts', import.meta.url), { type: 'module' })

/** A poster frame. Workers cannot decode video, so this runs on the page. */
async function videoFrame(file: File): Promise<File> {
  const video = document.createElement('video')
  const url = URL.createObjectURL(file)
  try {
    await new Promise<void>((resolve, reject) => {
      video.muted = true
      video.playsInline = true
      video.preload = 'auto'
      video.onloadeddata = () => resolve()
      video.onerror = () => reject(new Error('This browser cannot read this video'))
      video.src = url
    })
    const canvas = document.createElement('canvas')
    canvas.width = video.videoWidth
    canvas.height = video.videoHeight
    canvas.getContext('2d')?.drawImage(video, 0, 0)
    const frame = await new Promise<Blob | null>(resolve => canvas.toBlob(resolve, 'image/png'))
    if (!frame) throw new Error('Could not take a poster frame from this video')
    return new File([frame], 'poster.png', { type: frame.type })
  }
  finally {
    video.removeAttribute('src')
    video.load()
    URL.revokeObjectURL(url)
  }
}

interface SignedUpload {
  key: string
  url: string
  headers: Record<string, string>
}

/** XHR rather than fetch: it is still the only way to get upload progress. */
function put(target: SignedUpload, blob: Blob, onSent: (bytes: number) => void): Promise<void> {
  return new Promise((resolve, reject) => {
    const request = new XMLHttpRequest()
    request.open('PUT', target.url)
    for (const [name, value] of Object.entries(target.headers)) request.setRequestHeader(name, value)
    request.upload.addEventListener('progress', event => onSent(event.loaded))
    request.addEventListener('load', () => {
      if (request.status >= 200 && request.status < 300) {
        onSent(blob.size)
        resolve()
      }
      else {
        reject(new Error(`Upload to storage failed (${request.status})`))
      }
    })
    request.addEventListener('error', () => reject(new Error('Upload to storage failed')))
    request.addEventListener('abort', () => reject(new Error('Upload cancelled')))
    request.send(blob)
  })
}

/** Alt text from the album and file name, within the server's 500-byte limit. */
function altText(album: Album, file: File): string {
  const name = file.name.replace(/\.[^.]*$/, '').replace(/[-_]+/g, ' ')
  // 120 characters are at most 480 bytes of UTF-8.
  return `${album.title} – ${name}`.slice(0, 120)
}

async function uploadOne(
  worker: Worker,
  album: Album,
  file: File,
  onProgress: (fraction: number) => void,
): Promise<UploadResult> {
  const video = VIDEO_EXTENSIONS.includes(extensionOf(file))
  const compressed = await compressInWorker(worker, video ? await videoFrame(file) : file)
  const display: Blob = video ? file : compressed.display

  const signed = await call<{ thumb: SignedUpload, display: SignedUpload }>('/media/presign', 'POST', {
    albumId: album.id,
    kind: video ? 'video' : 'image',
    thumbBytes: compressed.thumb.size,
    displayBytes: display.size,
    aspectRatio: compressed.aspectRatio,
    alt: altText(album, file),
    ...(video ? { displayExt: extensionOf(file) } : {}),
  })

  const total = compressed.thumb.size + display.size
  await put(signed.thumb, compressed.thumb, sent => onProgress(sent / total))
  await put(signed.display, display, sent => onProgress((compressed.thumb.size + sent) / total))

  const committed = await call<{ bytesStored: number }>('/media/commit', 'POST', {
    albumId: album.id,
    thumbKey: signed.thumb.key,
    displayKey: signed.display.key,
  })
  return { originalBytes: file.size, storedBytes: committed.bytesStored }
}

/**
 * Uploads files that passed `rejectionReason`, two at a time. One failure does
 * not stop the rest, but a lost session rejects the whole batch.
 */
export async function uploadBatch(
  album: Album,
  files: File[],
  on: {
    progress: (index: number, fraction: number) => void
    done: (index: number, result: UploadResult) => void
    failed: (index: number, message: string) => void
  },
): Promise<void> {
  let next = 0
  let signedOut: SessionError | undefined

  const lane = async () => {
    let worker = newWorker()
    try {
      while (!signedOut && next < files.length) {
        const index = next++
        try {
          on.done(index, await uploadOne(worker, album, files[index]!, f => on.progress(index, f)))
        }
        catch (cause) {
          if (cause instanceof SessionError) {
            signedOut = cause
            return
          }
          on.failed(index, cause instanceof Error ? cause.message : 'Upload failed')
          // The failure may have been the worker dying.
          worker.terminate()
          worker = newWorker()
        }
      }
    }
    finally {
      worker.terminate()
    }
  }

  await Promise.all(Array.from({ length: Math.min(CONCURRENCY, files.length) }, lane))
  if (signedOut) throw signedOut
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 ** 2) return `${(bytes / 1024).toFixed(0)} KB`
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`
  return `${(bytes / 1024 ** 3).toFixed(2)} GB`
}

/** e.g. `12.4 MB → 240 KB, 98% saved`. */
export function describeSavings({ originalBytes, storedBytes }: UploadResult): string {
  const sizes = `${formatBytes(originalBytes)} → ${formatBytes(storedBytes)}`
  const saved = Math.floor((1 - storedBytes / originalBytes) * 100)
  return saved > 0 ? `${sizes}, ${saved}% saved` : sizes
}
