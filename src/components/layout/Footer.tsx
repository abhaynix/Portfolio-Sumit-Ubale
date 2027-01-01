import { useSyncExternalStore } from 'react'
import { Link } from 'react-router-dom'

/** Site-links nav kept from index.html — these are the indexed SEO routes. */
const FOOTER_LINKS = [
  { label: 'Wedding Photographer Shrigonda', to: '/wedding-photographer-shrigonda' },
  { label: 'Pre-Wedding Shoot Ahilyanagar', to: '/pre-wedding-shoot-ahilyanagar' },
  { label: 'Candid Photographer Maharashtra', to: '/candid-photographer-maharashtra' },
  { label: 'Cinematic Wedding Films Maharashtra', to: '/cinematic-wedding-films-maharashtra' },
  { label: 'Services', to: '/service/weddings' },
  { label: 'Portfolio', to: '/portfolio' },
  { label: 'Albums', to: '/albums' },
]

declare const __BUILD_YEAR__: number

/** The year does not change under an open tab: nothing to subscribe to. */
const subscribe = () => () => {}

export function Footer() {
  // The build year while hydrating, to match the prerendered HTML, then the
  // visitor's year.
  const year = useSyncExternalStore(subscribe, () => new Date().getFullYear(), () => __BUILD_YEAR__)

  return (
    <footer className="footer" role="contentinfo">
      <div className="container">
        <nav aria-label="Site links" className="footer-links">
          <ul>
            {FOOTER_LINKS.map(link => (
              <li key={link.to}>
                <Link to={link.to}>{link.label}</Link>
              </li>
            ))}
          </ul>
        </nav>

        <p className="footer-text">
          &copy; {year} Sumit Ubale Photography. All rights reserved.
        </p>
      </div>
    </footer>
  )
}
