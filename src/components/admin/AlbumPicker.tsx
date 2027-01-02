import { useState } from 'react'
import type { Album, NewAlbum, Visibility } from '../../lib/api'

const EXPIRY_SECONDS = 30 * 24 * 60 * 60
const SLUG = '[a-z0-9]([a-z0-9\\-]{0,62}[a-z0-9])?'

export function AlbumPicker({ albums, selected, disabled, onSelect, onCreate }: {
  albums: Album[]
  selected: string
  disabled: boolean
  onSelect: (id: string) => void
  /** Resolves to false when the album was not created. */
  onCreate: (album: NewAlbum) => Promise<boolean>
}) {
  const [creating, setCreating] = useState(false)
  const [saving, setSaving] = useState(false)
  const [visibility, setVisibility] = useState<Visibility>('public')

  const submit = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const form = new FormData(event.currentTarget)
    const text = (name: string) => String(form.get(name) ?? '').trim()
    const drive = text('drive')

    setSaving(true)
    const created = await onCreate({
      slug: text('slug'),
      title: text('title'),
      category: text('category'),
      visibility,
      ...(visibility === 'pin' ? { pin: text('pin') } : {}),
      ...(drive ? { driveDownloadUrl: drive } : {}),
      ...(form.get('expires') ? { expiresAt: Math.floor(Date.now() / 1000) + EXPIRY_SECONDS } : {}),
    })
    setSaving(false)
    if (created) setCreating(false)
  }

  return (
    <section className="admin-album">
      <div className="album-select">
        <label className="form-label" htmlFor="album">Album</label>
        <select
          id="album"
          className="form-input"
          value={selected}
          disabled={disabled}
          onChange={event => onSelect(event.target.value)}
        >
          <option value="">Choose an album…</option>
          {albums.map(album => (
            <option key={album.id} value={album.id}>
              {`${album.title} (${album.slug}, ${album.visibility})`}
            </option>
          ))}
        </select>
        <button className="btn btn--quiet btn--sm" type="button" onClick={() => setCreating(open => !open)}>
          {creating ? 'Close' : 'New album'}
        </button>
      </div>

      {creating && (
        <form className="album-form" onSubmit={submit}>
          <label className="form-label">
            Title
            <input className="form-input" name="title" required />
          </label>
          <label className="form-label">
            Slug
            <input className="form-input" name="slug" pattern={SLUG} title="Lowercase letters, digits and hyphens" required />
          </label>
          <label className="form-label">
            Category
            <input className="form-input" name="category" required />
          </label>
          <label className="form-label">
            Visibility
            <select className="form-input" value={visibility} onChange={event => setVisibility(event.target.value as Visibility)}>
              <option value="public">Public</option>
              <option value="unlisted">Unlisted</option>
              <option value="pin">PIN protected</option>
              <option value="private">Private</option>
            </select>
          </label>
          {visibility === 'pin' && (
            <label className="form-label">
              PIN (6+ characters)
              <input className="form-input" name="pin" type="password" autoComplete="new-password" minLength={6} maxLength={64} required />
            </label>
          )}
          <label className="form-label album-wide">
            Google Drive full-resolution URL (optional)
            <input className="form-input" name="drive" type="url" pattern="https://.*" title="Must start with https://" />
          </label>
          <label className="album-check album-wide">
            <input name="expires" type="checkbox" />
            Expires in 30 days
          </label>
          <button className="btn btn--solid album-wide" type="submit" disabled={saving}>
            {saving ? 'Creating…' : 'Create album'}
          </button>
        </form>
      )}
    </section>
  )
}
