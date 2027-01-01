import { useEffect, useLayoutEffect, useRef } from 'react'
import { CATEGORY_LABELS } from '../../lib/categories'
import { formatCategoryName } from '../../lib/site'

export type FilterVariant = 'chips' | 'buttons'

/**
 * The one filter control. `chips` is the scrollable rail on /portfolio
 * (.filter-chip), `buttons` the pill row used on the home page and /gallery
 * (.category-btn) — both class vocabularies already exist in the stylesheets.
 *
 * A single dark pill slides between selections. It is measured after mount;
 * until then the selected button paints itself, so prerendered HTML is right.
 */
export function CategoryFilter({
  categories,
  active,
  onSelect,
  variant = 'buttons',
  labels = CATEGORY_LABELS,
}: {
  categories: readonly string[]
  active: string
  onSelect: (category: string) => void
  variant?: FilterVariant
  labels?: Record<string, string>
}) {
  const isChips = variant === 'chips'
  const containerClass = isChips ? 'filter-chips-container' : 'portfolio-categories'
  const itemClass = isChips ? 'filter-chip' : 'category-btn'
  const railRef = useRef<HTMLDivElement>(null)
  const pillRef = useRef<HTMLSpanElement>(null)
  const last = useRef<DOMRect | null>(null)

  const place = (animate: boolean) => {
    const rail = railRef.current
    const pill = pillRef.current
    const button = rail?.querySelector<HTMLElement>('[aria-pressed="true"]')
    if (!rail || !pill || !button) return

    const { offsetLeft: x, offsetTop: y, offsetWidth: width, offsetHeight: height } = button
    const to = `translate(${x}px, ${y}px)`
    const from = last.current
    pill.style.width = `${width}px`
    pill.style.height = `${height}px`
    pill.style.transform = to
    rail.classList.add('has-indicator')

    if (animate && from && !window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      pill.animate(
        [{ transform: `translate(${from.x}px, ${from.y}px) scaleX(${from.width / width})` }, { transform: to }],
        { duration: 260, easing: 'cubic-bezier(0.77, 0, 0.175, 1)' },
      )
    }
    last.current = new DOMRect(x, y, width, height)

    // On a scrolling rail, bring the selection into view (the rail only, never
    // the page).
    if (x < rail.scrollLeft || x + width > rail.scrollLeft + rail.clientWidth) {
      rail.scrollTo({ left: x - (rail.clientWidth - width) / 2, behavior: 'instant' })
    }
  }

  useLayoutEffect(() => place(true), [active, categories.length])

  // Re-measure, without motion, when fonts load or the rail changes width.
  useEffect(() => {
    const rail = railRef.current
    if (!rail) return
    const observer = new ResizeObserver(() => place(false))
    observer.observe(rail)
    rail.querySelectorAll('button').forEach(button => observer.observe(button))
    return () => observer.disconnect()
  }, [categories.length])

  return (
    <div ref={railRef} className={containerClass} role="group" aria-label="Portfolio categories">
      <span ref={pillRef} className="filter-indicator" aria-hidden="true" />
      {categories.map((slug) => {
        const selected = slug === active
        return (
          <button
            key={slug}
            type="button"
            className={`${itemClass}${selected ? ' active' : ''}`}
            data-category={slug}
            aria-pressed={selected}
            onClick={() => onSelect(slug)}
          >
            {labels[slug] ?? formatCategoryName(slug)}
          </button>
        )
      })}
    </div>
  )
}
