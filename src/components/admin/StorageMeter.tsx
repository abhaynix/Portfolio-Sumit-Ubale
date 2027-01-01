import type { StorageUse } from '../../lib/api'
import { formatBytes } from '../../lib/api'

export function StorageMeter({ storage }: { storage: StorageUse }) {
  const { usedBytes, freeTierBytes, warningThresholdReached } = storage

  return (
    <section className="admin-storage">
      <label className="form-label" htmlFor="storage">
        {`Storage: ${formatBytes(usedBytes)} of ${formatBytes(freeTierBytes)}`}
      </label>
      <progress id="storage" max={freeTierBytes} value={usedBytes} />
      {warningThresholdReached && (
        <p className="admin-warning" role="alert">
          Over 80% of the free storage is used. Delete media you no longer need.
        </p>
      )}
    </section>
  )
}
