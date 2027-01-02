/**
 * Typed models for GET /api/portfolio (server/src/routes/public_portfolio.rs)
 * and public/data/services.json.
 */

export type MediaType = 'image' | 'video'

export interface PortfolioCategory {
  id: string
  name: string
  /** Key into `PortfolioData.portfolio.images`. `all` is the pseudo-category. */
  slug: string
}

export interface PortfolioImage {
  id: string
  title: string
  type: MediaType
  /** The display image or video, or the embed URL. */
  src: string
  thumbSrc: string
  displaySrc: string
  /** A YouTube or Vimeo player URL; such a video has no stored files. */
  embedUrl?: string
  alt: string
  /** CSS aspect-ratio string, e.g. "3/4" or "16/9". */
  aspectRatio: string
}

export interface PortfolioData {
  portfolio: {
    categories: PortfolioCategory[]
    images: Record<string, PortfolioImage[]>
  }
  nextCursor: string | null
}

/** A portfolio image with the category key it was found under attached. */
export interface GalleryItem extends PortfolioImage {
  category: string
}

/** Anything the lightbox can display. */
export interface LightboxItem {
  src: string
  thumbSrc?: string
  embedUrl?: string
  type: MediaType
  title?: string
  alt?: string
  category?: string
  poster?: string
}

export interface ServiceGalleryItem {
  src: string
  alt: string
  type?: MediaType
}

export interface Service {
  slug: string
  title: string
  heroDescription: string
  story: string
  mediaType: 'photos' | 'videos' | 'mixed'
  deliverables: string[]
  gallery: ServiceGalleryItem[]
}

export interface ServicesData {
  services: Service[]
}
