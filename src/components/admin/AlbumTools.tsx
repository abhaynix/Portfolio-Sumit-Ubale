import { useState } from 'react'
import type { Album, AlbumChange, Visibility } from '../../lib/api'

/** Settings and extras for the selected album. */
export function AlbumTools({ album, onUpdate, onEmbed }: {
  album: Album
  /** Both resolve to false when nothing was saved. */
  onUpdate: (change: AlbumChange) => Promise<boolean>
  onEmbed: (url: string, alt: string) => Promise<boolean>
}) {
  const [saved, setSaved] = useState('')
  const shared = album.visibility === 'unlisted' || album.visibility === 'pin'

  const save = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const form = new FormData(event.currentTarget)
    const pin = String(form.get('pin') ?? '')
    const ok = await onUpdate({
      visibility: String(form.get('visibility')) as Visibility,
      driveDownloadUrl: String(form.get('drive') ?? '').trim(),
      ...(pin ? { pin } : {}),
      ...(form.get('extend') ? { expiresInDays: 30 } : {}),
    })
    setSaved(ok ? 'Saved' : '')
  }

  const embed = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const element = event.currentTarget
    const form = new FormData(element)
    if (await onEmbed(String(form.get('url')), String(form.get('alt')))) element.reset()
  }

  return (
    <section className="admin-album">
      {shared && (
        <p>
          Client link:
          {' '}
          <a href={`/share/${album.slug}`} target="_blank" rel="noreferrer">{`/share/${album.slug}`}</a>
        </p>
      )}
      <details>
        <summary>Album settings</summary>
        <form className="album-form" onSubmit={save}>
          <label className="form-label">
            Visibility
            <select className="form-input" name="visibility" defaultValue={album.visibility}>
              <option value="public">Public</option>
              <option value="unlisted">Unlisted</option>
              <option value="pin">PIN protected</option>
              <option value="private">Private</option>
            </select>
          </label>
          <label className="form-label">
            New PIN (6+ characters)
            <input className="form-input" name="pin" type="password" autoComplete="new-password" minLength={6} maxLength={64} />
          </label>
          <label className="form-label album-wide">
            Google Drive full-resolution URL
            <input className="form-input" name="drive" type="url" pattern="https://.*" defaultValue={album.driveDownloadUrl ?? ''} />
          </label>
          <label className="album-check album-wide">
            <input name="extend" type="checkbox" />
            Set expiry to 30 days from now
          </label>
          <button className="btn btn--quiet album-wide" type="submit">{saved || 'Save settings'}</button>
        </form>
      </details>
      <details>
        <summary>Add a YouTube or Vimeo film</summary>
        <form className="album-form" onSubmit={embed}>
          <label className="form-label">
            Link
            <input className="form-input" name="url" type="url" required />
          </label>
          <label className="form-label">
            Description
            <input className="form-input" name="alt" maxLength={120} required />
          </label>
          <button className="btn btn--quiet album-wide" type="submit">Add film</button>
        </form>
      </details>
    </section>
  )
}
