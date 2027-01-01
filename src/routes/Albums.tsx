import { useEffect, useMemo, useRef, useState } from 'react'
import { Link } from 'react-router-dom'
import { PageHeader } from '../components/layout/PageHeader'
import { ALBUMS_WHATSAPP_MESSAGE, WhatsAppCTA } from '../components/whatsapp/WhatsAppCTA'
import { usePortfolioData } from '../hooks/usePortfolioData'
import { useReveal } from '../hooks/useReveal'
import { Seo } from '../lib/seo'

/** Sirv needs `profile=true` on the cover URL for colour accuracy. */
function withSirvProfile(src: string): string {
  if (!src.includes('sirv.com') || src.includes('profile=true')) return src
  return `${src}${src.includes('?') ? '&' : '?'}profile=true`
}

export function Albums() {
  const gridRef = useRef<HTMLDivElement>(null)
  const { data } = usePortfolioData()

  // The cover is a random still, as it was before — seeded after mount so the
  // choice never differs between the prerendered HTML and the first render.
  const [seed, setSeed] = useState(0)
  useEffect(() => setSeed(Math.random()), [])

  const albums = useMemo(() => {
    if (!data) return []

    return data.portfolio.categories
      .filter(category => category.slug !== 'all' && (data.portfolio.images[category.slug]?.length ?? 0) > 0)
      .map((category) => {
        const stills = (data.portfolio.images[category.slug] ?? []).filter(item => item.type === 'image')
        const cover = stills[Math.floor(seed * stills.length)]
        return {
          ...category,
          // A category with only films has no still: the card stays dark.
          cover: cover ? withSirvProfile(cover.src) : null,
        }
      })
  }, [data, seed])

  useReveal(gridRef, '.album-card', {}, [albums.length])

  return (
    <>
      <Seo
        title="Wedding Albums - Sumit Ubale Photography"
        description="Wedding album collections and prints by Sumit Ubale. Premium wedding photography albums in Shrigonda, Maharashtra."
        canonical="https://supf.in/albums"
        ogTitle="Wedding Albums - Sumit Ubale Photography"
        ogDescription="Premium wedding album collections. Shrigonda, Maharashtra."
        twitterTitle="Wedding Albums - Sumit Ubale Photography"
        twitterDescription="Premium wedding album collections. Shrigonda, Maharashtra."
      />

      <section className="albums-page">
        <div className="container">
          <PageHeader
            title="Our Albums"
            subtitle="Explore our categorized collections of moments captured in time."
          />

          <div className="albums-grid" id="albums-grid" ref={gridRef}>
            {albums.map(album => (
              <Link
                key={album.slug}
                className="album-card"
                to={`/gallery?category=${album.slug}`}
                aria-label={`${album.name} gallery`}
              >
                {album.cover && (
                  <img
                    src={album.cover}
                    alt=""
                    className="album-image"
                    loading="lazy"
                    // A dead image link leaves the dark card, not a broken glyph.
                    onError={(e) => { e.currentTarget.hidden = true }}
                  />
                )}
                <div className="album-content">
                  <h2 className="album-title">{album.name}</h2>
                  <span className="album-learn-more">Learn More</span>
                </div>
              </Link>
            ))}
          </div>
        </div>
      </section>

      <WhatsAppCTA message={ALBUMS_WHATSAPP_MESSAGE} />
    </>
  )
}

export const Component = Albums
export default Albums
