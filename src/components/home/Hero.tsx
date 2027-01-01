import { useRef } from 'react'
import { usePageLoaded } from '../../hooks/usePageLoaded'
import { useReducedMotion } from '../../hooks/useReducedMotion'
import { useLazyVideo } from '../../hooks/useVideoPlayback'
import { gsap, ScrollTrigger, useGSAP } from '../../lib/gsap'

const HERO_POSTER = 'https://res.cloudinary.com/portfolio-sumit-ubale/image/upload/v1771091727/IMG_Hero_peub99.webp'
const HERO_VIDEO = 'https://exdevx.sirv.com/Haldi/Haldi.spin?profile=true'

/**
 * A slow settle on the media, a short rise for the copy, then scrubbed media
 * parallax.
 */
export function Hero() {
  const heroRef = useRef<HTMLElement>(null)
  const videoRef = useRef<HTMLVideoElement>(null)
  const reduced = useReducedMotion()
  const loaded = usePageLoaded()

  useLazyVideo(videoRef)

  useGSAP(() => {
    // Markup is visible by default, so reduced motion simply animates nothing.
    if (reduced || !loaded) return

    const hero = heroRef.current
    if (!hero) return

    const title = hero.querySelector('.hero-title')
    const subtitle = hero.querySelector('.hero-subtitle')
    const scrollCue = hero.querySelector('.hero-scroll-cue')
    const media = hero.querySelector('.hero-video') ?? hero.querySelector('.hero-media-wrapper')

    // The media sits inside an overflow:hidden wrapper and is held slightly
    // oversized, so it can settle and later drift without exposing an edge.
    if (media) gsap.set(media, { scale: 1.14, force3D: true })

    const entrance = gsap.timeline({ defaults: { ease: 'power4.out' } })

    if (media) {
      entrance.to(media, { scale: 1.06, duration: 2.4, ease: 'power2.out' }, 0)
    }

    // Name, then descriptor, then cue: short enough to read straight away.
    const copy = [title, subtitle, scrollCue].filter(Boolean)
    entrance.fromTo(copy,
      { opacity: 0, y: 20 },
      { opacity: 1, y: 0, duration: 0.7, stagger: 0.08 },
      0.1,
    )

    // Scrubbed parallax: the media drifts a little slower than the page.
    if (media) {
      gsap.to(media, {
        yPercent: 12,
        ease: 'none',
        force3D: true,
        scrollTrigger: {
          trigger: hero,
          start: 'top top',
          end: 'bottom top',
          scrub: true,
          invalidateOnRefresh: true,
        },
      })
    }

    ScrollTrigger.refresh()
  }, { scope: heroRef, dependencies: [reduced, loaded], revertOnUpdate: true })

  return (
    <section className="hero" id="home" ref={heroRef}>
      <div className="hero-media-wrapper">
        <video
          ref={videoRef}
          className="hero-video"
          autoPlay
          muted
          loop
          playsInline
          preload="none"
          poster={HERO_POSTER}
          data-src={HERO_VIDEO}
        />
        <div className="hero-overlay" />
      </div>
      <div className="hero-content">
        <h1 className="hero-title">
          Sumit Ubale
          {' '}
          <span className="hero-title-sub">Photography</span>
        </h1>
        <p className="hero-subtitle">
          Photographer in Shrigonda
          <br />
          Candid Wedding Photography & Cinematic Films
        </p>
      </div>
      <div className="hero-scroll-cue" aria-hidden="true"><span>Scroll</span></div>
    </section>
  )
}
