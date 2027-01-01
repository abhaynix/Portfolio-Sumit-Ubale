import { useLenis } from 'lenis/react'
import { useCallback, useEffect, useRef, useState } from 'react'
import type { LightboxController } from '../../hooks/useLightbox'
import { LightboxVideo } from './LightboxVideo'

const SWIPE_THRESHOLD = 48
/** Matches --duration-fast, the fade in lightbox-video.css. */
const EXIT_MS = 220

/**
 * Fullscreen preview. Ported from the Lightbox engine in
 * legacy/scripts/core.js: overlay/close/prev/next, keyboard navigation (in
 * useLightbox), touch swipe, and the custom video controls.
 */
export function Lightbox({ controller }: { controller: LightboxController }) {
  const { items, index, isOpen, close, next, prev } = controller

  // Held while closing: the gallery may swap its list under a fading dialog.
  const [shown, setShown] = useState({ item: items[index], index, total: items.length })
  if (isOpen && (shown.item !== items[index] || shown.index !== index || shown.total !== items.length)) {
    setShown({ item: items[index], index, total: items.length })
  }
  const { item } = shown

  const [mounted, setMounted] = useState(false)
  const [active, setActive] = useState(false)
  const dialogRef = useRef<HTMLDivElement>(null)
  const closeRef = useRef<HTMLButtonElement>(null)
  const [imageLoaded, setImageLoaded] = useState(false)
  const touchStartX = useRef(0)
  const touchCurrentX = useRef(0)
  const touching = useRef(false)
  const videoToggle = useRef<(() => void) | null>(null)
  const lenis = useLenis()

  // The CSS transitions off `.active`: added a frame after mounting, and
  // removed a fade ahead of unmounting.
  useEffect(() => {
    if (isOpen) {
      setMounted(true)
      const frame = requestAnimationFrame(() => setActive(true))
      return () => cancelAnimationFrame(frame)
    }
    setActive(false)
    dialogRef.current?.querySelector('video')?.pause()
    const timer = window.setTimeout(() => setMounted(false), EXIT_MS)
    return () => window.clearTimeout(timer)
  }, [isOpen])

  // Focus moves into the dialog and returns to whatever opened it.
  useEffect(() => {
    if (!isOpen) return
    const opener = document.activeElement as HTMLElement | null
    closeRef.current?.focus({ preventScroll: true })
    return () => opener?.focus({ preventScroll: true })
  }, [isOpen])

  // Smooth scrolling must not keep running behind the overlay.
  useEffect(() => {
    if (!isOpen || !lenis) return
    lenis.stop()
    return () => lenis.start()
  }, [isOpen, lenis])

  useEffect(() => setImageLoaded(false), [item?.src])

  useEffect(() => {
    if (!isOpen) return
    const onKeyDown = (e: KeyboardEvent) => {
      const dialog = dialogRef.current
      if (e.key === ' ') {
        // Buttons, sliders and the native video already handle Space.
        if ((e.target as HTMLElement).closest('button, input, select, video')) return
        if (!dialog?.querySelector('video')) return
        e.preventDefault()
        videoToggle.current?.()
      }
      if (e.key === 'Tab' && dialog) {
        const stops = [...dialog.querySelectorAll<HTMLElement>('button, input, select, video')]
        const first = stops[0]
        const end = stops[stops.length - 1]
        if (!dialog.contains(document.activeElement) || document.activeElement === (e.shiftKey ? first : end)) {
          e.preventDefault()
          ;(e.shiftKey ? end : first)?.focus()
        }
      }
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  }, [isOpen])

  const bindSpaceToggle = useCallback((toggle: () => void) => {
    videoToggle.current = toggle
  }, [])

  if ((!isOpen && !mounted) || !item) return null

  const isVideo = item.type === 'video'

  return (
    <div
      ref={dialogRef}
      id="lightbox"
      className={`lightbox${active ? ' active' : ''}`}
      style={{ display: 'flex' }}
      role="dialog"
      aria-modal="true"
      aria-label="Fullscreen gallery preview"
    >
      <div className="lightbox-overlay" onClick={close} />
      <div className="lightbox-content">
        <button ref={closeRef} className="lightbox-close" type="button" aria-label="Close preview" onClick={close}>&times;</button>
        <button className="lightbox-prev" type="button" aria-label="Previous item" onClick={prev}>&#8249;</button>
        <button className="lightbox-next" type="button" aria-label="Next item" onClick={next}>&#8250;</button>

        <div
          className="lightbox-media-container"
          onTouchStart={(e) => {
            if (e.touches.length !== 1) return
            touching.current = true
            touchStartX.current = e.touches[0]!.clientX
            touchCurrentX.current = e.touches[0]!.clientX
          }}
          onTouchMove={(e) => {
            if (!touching.current || e.touches.length !== 1) return
            touchCurrentX.current = e.touches[0]!.clientX
          }}
          onTouchEnd={() => {
            if (!touching.current) return
            touching.current = false
            const deltaX = touchCurrentX.current - touchStartX.current
            if (Math.abs(deltaX) < SWIPE_THRESHOLD) return
            if (deltaX < 0) next()
            else prev()
          }}
        >
          {isVideo
            ? <LightboxVideo item={item} onSpaceToggle={bindSpaceToggle} />
            : (
                <img
                  className="lightbox-image"
                  src={item.src}
                  alt={item.alt || item.title || 'Gallery preview'}
                  style={{ display: 'block', opacity: imageLoaded ? 1 : 0 }}
                  onLoad={() => setImageLoaded(true)}
                  onError={() => setImageLoaded(true)}
                />
              )}
        </div>

        <div className="lightbox-caption">
          <div className="lightbox-caption-copy">
            <h3>{item.title || (isVideo ? 'Video preview' : 'Image preview')}</h3>
            <p>{item.category || ''}</p>
          </div>
          <div className="lightbox-counter" aria-live="polite">
            {shown.index + 1} / {shown.total}
          </div>
        </div>
      </div>
    </div>
  )
}
