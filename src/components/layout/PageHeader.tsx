import type { ReactNode } from 'react'

/** The title block every non-home page opens with, clear of the fixed nav. */
export function PageHeader({ title, titleId, subtitle, eyebrow, children }: {
  title: ReactNode
  titleId?: string
  subtitle?: ReactNode
  /** Small line above the title, such as a back link. */
  eyebrow?: ReactNode
  /** Actions under the subtitle. */
  children?: ReactNode
}) {
  return (
    <header className="page-header">
      {eyebrow}
      <h1 className="page-title" id={titleId}>{title}</h1>
      {subtitle ? <p className="page-subtitle">{subtitle}</p> : null}
      {children}
    </header>
  )
}
