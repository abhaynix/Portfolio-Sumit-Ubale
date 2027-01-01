import { useLayoutEffect, useRef } from 'react'
import { Outlet, useLocation } from 'react-router-dom'

/**
 * Fades each new page in after a client-side navigation. Opacity only: a
 * transform here would become the containing block for the fixed WhatsApp
 * button and lightbox inside the page. The first load is left alone so the
 * prerendered HTML never flashes.
 */
export function RouteFade() {
  const ref = useRef<HTMLDivElement>(null)
  const { pathname } = useLocation()
  const shown = useRef(pathname)

  useLayoutEffect(() => {
    if (shown.current === pathname) return
    shown.current = pathname
    const fade = ref.current?.animate(
      [{ opacity: 0 }, { opacity: 1 }],
      { duration: 260, easing: 'cubic-bezier(0.23, 1, 0.32, 1)' },
    )
    return () => fade?.cancel()
  }, [pathname])

  return (
    <div ref={ref}>
      <Outlet />
    </div>
  )
}
