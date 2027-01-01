import { useSyncExternalStore } from 'react'
import { Link, useSearchParams } from 'react-router-dom'
import { Gallery } from '../components/gallery/Gallery'
import { EnquireCta } from '../components/layout/EnquireCta'
import { PageHeader } from '../components/layout/PageHeader'
import { WhatsAppCTA } from '../components/whatsapp/WhatsAppCTA'
import { usePortfolioData } from '../hooks/usePortfolioData'
import { Seo } from '../lib/seo'
import { formatCategoryName } from '../lib/site'

const subscribe = () => () => {}

export function GalleryPage() {
  const [searchParams] = useSearchParams()
  // The page is prerendered without a query string: read it after hydration.
  const hydrated = useSyncExternalStore(subscribe, () => true, () => false)
  const slug = (hydrated && (searchParams.get('category') ?? searchParams.get('c'))) || 'all'
  const { data } = usePortfolioData()

  const info = data?.portfolio.categories.find(entry => entry.slug === slug)
  const heading = info?.name ?? (slug === 'all' ? 'Gallery' : formatCategoryName(slug))

  return (
    <>
      <Seo
        title="Gallery - Sumit Ubale Photography | Wedding & Pre-Wedding Portfolio"
        description="Browse the full photography gallery – wedding, pre-wedding, haldi, engagement, and cinematic films by Sumit Ubale in Shrigonda, Maharashtra."
        canonical="https://supf.in/gallery"
        ogTitle="Gallery - Sumit Ubale Photography"
        ogDescription="Wedding, pre-wedding, and cinematic photography portfolio. Shrigonda, Maharashtra."
        twitterTitle="Gallery - Sumit Ubale Photography"
        twitterDescription="Wedding, pre-wedding, and cinematic photography portfolio. Shrigonda, Maharashtra."
      />

      <section className="gallery-page">
        <div className="container">
          <PageHeader
            title={heading}
            titleId="category-title"
            eyebrow={(
              <Link to="/#portfolio" className="back-link">
                <span aria-hidden="true">&larr;</span> Back to Portfolio
              </Link>
            )}
          />

          <Gallery />
        </div>
      </section>

      <EnquireCta />

      <WhatsAppCTA />
    </>
  )
}

export const Component = GalleryPage
export default GalleryPage
