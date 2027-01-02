import { Link } from 'react-router-dom'
import { PageHeader } from '../components/layout/PageHeader'
import { Seo } from '../lib/seo'

/**
 * Client-side 404. Reached when in-app navigation lands on an unknown path.
 *
 * The server answers unknown URLs with the prerendered /404 page and a 404 status.
 */
export function NotFound() {
  return (
    <>
      <Seo
        title="Page not found — Sumit Ubale Photography"
        description="The page you are looking for doesn't exist or may have been moved."
        canonical="https://supf.in/"
        robots="noindex,follow"
      />

      <section className="not-found">
        <PageHeader
          title="Page not found"
          eyebrow={<p className="caption text-gray">Error 404</p>}
          subtitle="Sorry, the page you are looking for doesn't exist or may have been moved."
        >
          <Link to="/" className="btn btn--solid">Back to Home</Link>
        </PageHeader>
      </section>
    </>
  )
}

export const Component = NotFound
export default NotFound
