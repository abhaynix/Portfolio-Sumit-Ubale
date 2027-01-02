import { useCallback, useEffect, useState } from 'react'
import { useParams } from 'react-router-dom'
import { GalleryGrid } from '../components/gallery/GalleryGrid'
import { Lightbox } from '../components/gallery/Lightbox'
import { useLightbox } from '../hooks/useLightbox'
import { Seo } from '../lib/seo'
import type { PortfolioImage } from '../types/portfolio'

type Share =
  | { locked: true, title: string, expiresAt: number | null }
  | {
    locked: false
    title: string
    expiresAt: number | null
    isDownloadExpired: boolean
    driveDownloadUrl: string | null
    media: PortfolioImage[]
  }

const NONE: PortfolioImage[] = []

function PinGate({ slug, onUnlocked }: { slug: string, onUnlocked: () => void }) {
  const [pin, setPin] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const submit = async (event: React.FormEvent) => {
    event.preventDefault()
    setBusy(true)
    setError(null)
    try {
      const response = await fetch(`/api/share/${encodeURIComponent(slug)}/unlock`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ pin }),
      })
      if (response.ok) onUnlocked()
      else if (response.status === 429) setError('Too many wrong PINs. Try again in 15 minutes.')
      else if (response.status === 401) setError('That PIN is not right.')
      else setError('Could not unlock the gallery. Try again later.')
    }
    catch {
      setError('Network error. Check your connection and try again.')
    }
    finally {
      setBusy(false)
    }
  }

  return (
    <form className="share-gate" onSubmit={submit}>
      <label htmlFor="share-pin">Enter the PIN you were given</label>
      <input
        id="share-pin"
        type="password"
        autoComplete="off"
        value={pin}
        onChange={event => setPin(event.target.value)}
        required
      />
      <button className="btn btn--solid" type="submit" disabled={busy}>
        {busy ? 'Checking…' : 'Open gallery'}
      </button>
      {error && <p role="alert">{error}</p>}
    </form>
  )
}

function Download({ share }: { share: Extract<Share, { locked: false }> }) {
  if (share.isDownloadExpired) {
    return (
      <div className="share-banner">
        <p>The download period for the full-resolution originals has ended. Contact us if you still need them.</p>
      </div>
    )
  }
  if (!share.driveDownloadUrl) return null
  const days = share.expiresAt === null ? null : Math.ceil((share.expiresAt - Date.now() / 1000) / 86_400)
  return (
    <div className="share-banner">
      {days !== null && <p>{`${days} ${days === 1 ? 'day' : 'days'} left to download your originals.`}</p>}
      <a className="btn btn--solid" href={share.driveDownloadUrl} target="_blank" rel="noopener noreferrer">
        Download Full-Res Originals
      </a>
    </div>
  )
}

export function ShareGallery() {
  const { slug = '' } = useParams()
  const [share, setShare] = useState<Share | null>(null)
  const [error, setError] = useState<string | null>(null)

  const load = useCallback(async () => {
    try {
      const response = await fetch(`/api/share/${encodeURIComponent(slug)}`)
      if (!response.ok) {
        setError(response.status === 404 ? 'This gallery does not exist.' : 'Could not load the gallery.')
        return
      }
      setShare(await response.json() as Share)
      setError(null)
    }
    catch {
      setError('Network error. Check your connection and reload.')
    }
  }, [slug])

  useEffect(() => {
    void load()
  }, [load])

  const items = share && !share.locked ? share.media : NONE
  const lightbox = useLightbox(items)

  return (
    <>
      <Seo
        title="Private Gallery - Sumit Ubale Photography"
        description="A private client gallery."
        robots="noindex, nofollow"
      />
      <section className="gallery-page">
        <div className="container share-page">
          <p className="share-brand">Sumit Ubale Photography</p>
          <h1>{share?.title ?? 'Private gallery'}</h1>

          {error && <p role="alert">{error}</p>}
          {!error && !share && <p>Loading…</p>}
          {share?.locked && <PinGate slug={slug} onUnlocked={() => void load()} />}
          {share && !share.locked && (
            <>
              <Download share={share} />
              <GalleryGrid items={items} onOpen={index => lightbox.open(index, items)} />
            </>
          )}
        </div>
      </section>
      <Lightbox controller={lightbox} />
    </>
  )
}

export const Component = ShareGallery
export default ShareGallery
