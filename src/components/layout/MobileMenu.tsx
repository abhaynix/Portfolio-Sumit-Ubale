import { useLenis } from 'lenis/react'
import type { CSSProperties } from 'react'
import { useEffect, useRef } from 'react'
import { Link } from 'react-router-dom'
import { SITE } from '../../lib/site'

const MOBILE_LINKS = [
  { label: 'Home', to: '/' },
  { label: 'Portfolio', to: '/#portfolio' },
  { label: 'Albums', to: '/albums' },
  { label: 'Gallery', to: '/portfolio' },
  { label: 'About', to: '/#about' },
  { label: 'Enquire', to: '/#contact' },
]

/** Position in the stagger, read by the CSS transition delay. */
const order = (i: number) => ({ '--i': i }) as CSSProperties

/**
 * Full-screen mobile overlay. The motion is all CSS (opacity and transform);
 * this component handles what CSS cannot: Escape, scroll lock and focus.
 */
export function MobileMenu({ open, onClose }: { open: boolean, onClose: () => void }) {
  const menuRef = useRef<HTMLDivElement>(null)
  const lenis = useLenis()

  useEffect(() => {
    if (!open) return

    const toggle = document.querySelector<HTMLButtonElement>('.nav-toggle')
    const behind = document.querySelectorAll<HTMLElement>('main, footer')
    // The overlay does not exist at desktop widths, so widening closes it.
    const desktop = window.matchMedia('(min-width: 768px)')
    const onResize = () => { if (desktop.matches) onClose() }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      onClose()
      toggle?.focus()
    }

    behind.forEach(el => { el.inert = true })
    document.body.classList.add('no-scroll')
    lenis?.stop()
    desktop.addEventListener('change', onResize)
    document.addEventListener('keydown', onKeyDown)
    menuRef.current?.querySelector('a')?.focus({ preventScroll: true })

    return () => {
      behind.forEach(el => { el.inert = false })
      document.body.classList.remove('no-scroll')
      lenis?.start()
      desktop.removeEventListener('change', onResize)
      document.removeEventListener('keydown', onKeyDown)
    }
  }, [open, onClose, lenis])

  return (
    <div id="mobile-menu" className={`mobile-menu${open ? ' active' : ''}`} ref={menuRef}>
      <div className="mobile-menu-container">
        <nav className="mobile-nav" aria-label="Mobile">
          {MOBILE_LINKS.map((link, i) => (
            <Link key={link.to} to={link.to} className="mobile-nav-link" style={order(i)} onClick={onClose}>
              {link.label}
            </Link>
          ))}
        </nav>
        <div className="mobile-menu-footer" style={order(MOBILE_LINKS.length)}>
          <p className="mobile-menu-text">Based in Shrigonda Maharashtra India</p>
          <div className="mobile-social">
            <a href={SITE.instagram} className="mobile-social-link" target="_blank" rel="noopener noreferrer">
              Instagram
            </a>
          </div>
        </div>
      </div>
    </div>
  )
}
