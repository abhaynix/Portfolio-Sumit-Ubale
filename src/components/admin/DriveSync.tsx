import { useCallback, useEffect, useState } from 'react'
import type { DriveStatus } from '../../lib/api'
import { getDriveStatus, startDriveSync } from '../../lib/api'

const POLL_MS = 3000

function badge(status: DriveStatus): string {
  if (!status.configured) return 'Not configured'
  if (status.running) return `Syncing… ${status.imported} imported`
  if (status.error) return 'Sync failed'
  if (status.finishedAt === null) return 'Not synced since restart'
  const failed = status.failures.length ? `, ${status.failures.length} failed` : ''
  return `${status.imported} imported${failed}`
}

export function DriveSync({ onError, onFinished }: {
  onError: (cause: unknown) => void
  onFinished: () => void
}) {
  const [status, setStatus] = useState<DriveStatus | null>(null)

  const refresh = useCallback(() => getDriveStatus().then(setStatus).catch(onError), [onError])

  useEffect(() => {
    void refresh()
  }, [refresh])

  const running = status?.running ?? false
  useEffect(() => {
    if (!running) return
    const timer = window.setInterval(() => void refresh(), POLL_MS)
    return () => {
      window.clearInterval(timer)
      onFinished()
    }
  }, [running, refresh, onFinished])

  const start = async () => {
    try {
      await startDriveSync()
      await refresh()
    }
    catch (cause) {
      onError(cause)
    }
  }

  if (!status) return null

  return (
    <section className="admin-drive">
      <div className="album-select">
        <button
          className="btn btn--quiet btn--sm"
          type="button"
          disabled={!status.configured || status.running}
          onClick={() => void start()}
        >
          Sync Google Drive
        </button>
        <span className="drive-badge" role="status">{badge(status)}</span>
      </div>

      {status.error && <p className="admin-error">{status.error}</p>}

      {status.folders.length > 0 && (
        <ul className="drive-list">
          {status.folders.map(folder => (
            <li key={folder.path}>
              <strong>{folder.path}</strong>
              {` ${folder.synced}/${folder.total} synced. `}
              {folder.safeToDelete ? 'Safe to delete: ' : ''}
              {folder.note}
            </li>
          ))}
        </ul>
      )}
      {status.failures.length > 0 && (
        <ul className="drive-list">
          {status.failures.map(failure => <li key={failure.path}>{`${failure.path}: ${failure.reason}`}</li>)}
        </ul>
      )}
    </section>
  )
}
