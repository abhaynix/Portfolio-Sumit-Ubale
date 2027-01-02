import { useState } from 'react'
import type { Media } from '../../lib/api'
import { formatBytes } from '../../lib/api'

export function MediaCard({ file, onDelete }: {
  file: Media
  onDelete: (file: Media) => Promise<void>
}) {
  const [confirming, setConfirming] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [failed, setFailed] = useState(false)

  const remove = async () => {
    setDeleting(true)
    setFailed(false)
    try {
      await onDelete(file)
    }
    catch {
      // The panel surfaces the message; the card just stops pretending.
      setFailed(true)
      setDeleting(false)
      setConfirming(false)
    }
  }

  return (
    <li className={`media-card${deleting ? ' is-deleting' : ''}`}>
      <div className="media-preview">
        {file.embedUrl
          ? <iframe src={file.embedUrl} title={file.alt} loading="lazy" allowFullScreen />
          : file.kind === 'video'
          ? (
              // The poster is the stored thumbnail, so nothing else is fetched
              // until playback.
              <video src={file.displayUrl} poster={file.thumbUrl} controls preload="none" playsInline />
            )
          : (
              <img src={file.thumbUrl} alt={file.alt} loading="lazy" decoding="async" />
            )}
      </div>

      <div className="media-meta">
        <p className="media-name" title={file.alt}>{file.alt}</p>
        <p className="media-detail">
          {formatBytes(file.bytesStored)}
          {' · '}
          {file.albumSlug}
          {' · '}
          {new Date(file.createdAt * 1000).toLocaleDateString()}
        </p>
        {failed && <p className="media-detail is-error">Delete failed</p>}
      </div>

      {confirming
        ? (
            <div className="media-confirm">
              <button className="btn btn--danger btn--sm" type="button" disabled={deleting} onClick={remove}>
                {deleting ? 'Deleting…' : 'Confirm'}
              </button>
              <button className="btn btn--quiet btn--sm" type="button" disabled={deleting} onClick={() => setConfirming(false)}>
                Cancel
              </button>
            </div>
          )
        : (
            <button
              className="btn btn--quiet btn--sm"
              type="button"
              onClick={() => setConfirming(true)}
            >
              Delete
            </button>
          )}
    </li>
  )
}
