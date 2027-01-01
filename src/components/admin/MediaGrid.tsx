import type { Media } from '../../lib/api'
import { MediaCard } from './MediaCard'

export function MediaGrid({ title, files, onDelete }: {
  title: string
  files: Media[]
  onDelete: (file: Media) => Promise<void>
}) {
  return (
    <section className="media-section">
      <h2 className="media-heading">
        {title}
        {' '}
        <span className="media-count">{files.length}</span>
      </h2>

      {files.length === 0
        ? <p className="admin-empty">Nothing here yet.</p>
        : (
            <ul className="media-grid">
              {files.map(file => (
                <MediaCard key={file.id} file={file} onDelete={onDelete} />
              ))}
            </ul>
          )}
    </section>
  )
}
