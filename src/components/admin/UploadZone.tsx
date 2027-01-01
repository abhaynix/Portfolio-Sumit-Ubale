import { useRef, useState } from 'react'
import type { UploadResult } from '../../lib/api'
import { ACCEPT_ATTRIBUTE, ACCEPTED_EXTENSIONS, describeSavings } from '../../lib/api'

export interface UploadProgress {
  name: string
  fraction: number
  error?: string
  result?: UploadResult
}

export function UploadZone({ onFiles, uploads, busy, ready }: {
  onFiles: (files: File[]) => void
  uploads: UploadProgress[]
  busy: boolean
  /** False until an album is chosen. */
  ready: boolean
}) {
  const inputRef = useRef<HTMLInputElement>(null)
  const [dragging, setDragging] = useState(false)
  const disabled = busy || !ready

  const accept = (list: FileList | null) => {
    const files = Array.from(list ?? [])
    if (files.length && !disabled) onFiles(files)
  }

  return (
    <section className="admin-upload">
      <div
        className={`upload-zone${dragging ? ' is-dragging' : ''}`}
        onDragOver={(event) => {
          event.preventDefault()
          setDragging(true)
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(event) => {
          event.preventDefault()
          setDragging(false)
          accept(event.dataTransfer.files)
        }}
      >
        <p className="upload-hint">{ready ? 'Drop files here' : 'Choose an album first'}</p>
        <button
          className="btn btn--solid"
          type="button"
          disabled={disabled}
          onClick={() => inputRef.current?.click()}
        >
          {busy ? 'Uploading…' : 'Upload Files'}
        </button>
        <p className="upload-types">{ACCEPTED_EXTENSIONS.join(' · ')}</p>
        <p className="upload-hint">
          Photos are resized to WebP before upload. Videos up to 20 MB; for full films use an
          unlisted YouTube or Vimeo embed.
        </p>

        <input
          ref={inputRef}
          className="sr-only"
          type="file"
          multiple
          accept={ACCEPT_ATTRIBUTE}
          onChange={(event) => {
            accept(event.target.files)
            // Allows re-picking the same file after a failure.
            event.target.value = ''
          }}
        />
      </div>

      {uploads.length > 0 && (
        <ul className="upload-list">
          {uploads.map((upload, index) => (
            // Names can repeat across folders; the list is only ever replaced.
            <li key={index} className={upload.error ? 'is-failed' : upload.result ? 'is-done' : ''}>
              <span className="upload-name">{upload.name}</span>
              {upload.error && <span className="upload-status">{upload.error}</span>}
              {upload.result && <span className="upload-status">{describeSavings(upload.result)}</span>}
              {!upload.error && !upload.result && (
                <>
                  <span className="upload-bar" aria-hidden="true">
                    <span className="upload-bar-fill" style={{ transform: `scaleX(${upload.fraction})` }} />
                  </span>
                  <span className="upload-status">{`${Math.round(upload.fraction * 100)}%`}</span>
                </>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
