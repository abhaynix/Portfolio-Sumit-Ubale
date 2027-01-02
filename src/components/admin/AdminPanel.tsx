import { useCallback, useEffect, useMemo, useState } from 'react'
import type { Album, AlbumChange, Media, NewAlbum, StorageUse, UploadResult } from '../../lib/api'
import {
  addEmbed,
  createAlbum,
  deleteMedia,
  getStorage,
  listAlbums,
  listMedia,
  logout,
  rejectionReason,
  SessionError,
  updateAlbum,
  uploadBatch,
} from '../../lib/api'
import { AlbumPicker } from './AlbumPicker'
import { AlbumTools } from './AlbumTools'
import { DriveSync } from './DriveSync'
import { MediaGrid } from './MediaGrid'
import { StorageMeter } from './StorageMeter'
import type { UploadProgress } from './UploadZone'
import { UploadZone } from './UploadZone'

export function AdminPanel({ initialFiles, initialError, onSignedOut }: {
  /** Fetched by the route's session probe. */
  initialFiles: Media[]
  initialError: string | null
  onSignedOut: () => void
}) {
  const [files, setFiles] = useState<Media[]>(initialFiles)
  const [albums, setAlbums] = useState<Album[]>([])
  const [albumId, setAlbumId] = useState('')
  const [storage, setStorage] = useState<StorageUse | null>(null)
  const [error, setError] = useState<string | null>(initialError)
  const [uploads, setUploads] = useState<UploadProgress[]>([])
  const [uploading, setUploading] = useState(false)

  /** Any 401 means the session lapsed: drop straight back to the login form. */
  const handle = useCallback((cause: unknown) => {
    if (cause instanceof SessionError) {
      onSignedOut()
      return
    }
    setError(cause instanceof Error ? cause.message : 'Something went wrong')
  }, [onSignedOut])

  const load = useCallback(async () => {
    // Settled one by one: a storage outage must not hide the albums.
    await Promise.all([
      listMedia().then(setFiles).catch(handle),
      listAlbums().then(setAlbums).catch(handle),
      getStorage().then(setStorage).catch(handle),
    ])
  }, [handle])

  useEffect(() => {
    void load()
  }, [load])

  const onCreate = async (album: NewAlbum) => {
    try {
      const created = await createAlbum(album)
      setAlbums(current => [created, ...current])
      setAlbumId(created.id)
      setError(null)
      return true
    }
    catch (cause) {
      handle(cause)
      return false
    }
  }

  const selected = albums.find(entry => entry.id === albumId)
  const reload = useCallback(() => void load(), [load])

  const attempt = async (action: () => Promise<unknown>) => {
    try {
      await action()
      setError(null)
      await load()
      return true
    }
    catch (cause) {
      handle(cause)
      return false
    }
  }

  const onFiles = async (chosen: File[]) => {
    const album = albums.find(entry => entry.id === albumId)
    if (!album) return
    setError(null)

    const rows = chosen.map((file): UploadProgress => {
      const reason = rejectionReason(file)
      return { name: file.name, fraction: 0, ...(reason ? { error: reason } : {}) }
    })
    setUploads(rows)

    // Row numbers of the files being sent.
    const accepted = rows.flatMap((row, index) => (row.error ? [] : [index]))
    const update = (index: number, change: Partial<UploadProgress>) => {
      setUploads(current => current.map((row, i) => (i === accepted[index] ? { ...row, ...change } : row)))
    }

    setUploading(true)
    try {
      await uploadBatch(album, accepted.map(index => chosen[index]!), {
        progress: (index, fraction) => update(index, { fraction }),
        done: (index, result: UploadResult) => update(index, { result }),
        failed: (index, message) => update(index, { error: message }),
      })
      await load()
    }
    catch (cause) {
      handle(cause)
    }
    finally {
      setUploading(false)
    }
  }

  const onDelete = async (file: Media) => {
    try {
      await deleteMedia(file)
      setFiles(current => current.filter(entry => entry.id !== file.id))
      setError(null)
      void getStorage().then(setStorage).catch(handle)
    }
    catch (cause) {
      handle(cause)
      throw cause
    }
  }

  const onLogout = async () => {
    try {
      await logout()
    }
    finally {
      onSignedOut()
    }
  }

  const { images, videos } = useMemo(() => ({
    images: files.filter(file => file.kind === 'image'),
    videos: files.filter(file => file.kind === 'video'),
  }), [files])

  return (
    <div className="admin-panel">
      <header className="admin-header">
        <h1 className="admin-title">Admin</h1>
        <button
          className="btn btn--quiet btn--sm"
          type="button"
          onClick={() => {
            setError(null)
            void load()
          }}
        >
          Refresh
        </button>
      </header>

      {error && <p className="admin-error" role="alert">{error}</p>}

      {storage && <StorageMeter storage={storage} />}

      <AlbumPicker
        albums={albums}
        selected={albumId}
        disabled={uploading}
        onSelect={setAlbumId}
        onCreate={onCreate}
      />

      <DriveSync onError={handle} onFinished={reload} />

      {selected && (
        <AlbumTools
          key={selected.id}
          album={selected}
          onUpdate={(change: AlbumChange) => attempt(() => updateAlbum(selected.id, change))}
          onEmbed={(url, alt) => attempt(() => addEmbed(selected.id, url, alt))}
        />
      )}

      <UploadZone
        onFiles={chosen => void onFiles(chosen)}
        uploads={uploads}
        busy={uploading}
        ready={albumId !== ''}
      />

      <MediaGrid title="Images" files={images} onDelete={onDelete} />
      <MediaGrid title="Videos" files={videos} onDelete={onDelete} />

      <footer className="admin-footer">
        <button className="btn btn--quiet btn--sm" type="button" onClick={() => void onLogout()}>
          Logout
        </button>
      </footer>
    </div>
  )
}
