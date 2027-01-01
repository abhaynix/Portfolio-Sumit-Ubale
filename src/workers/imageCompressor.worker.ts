/**
 * Turns one photo into the two WebP files the site serves. Runs in a worker so
 * a large batch does not freeze the admin panel.
 */

const THUMB = { maxWidth: 400, quality: 0.78 }
const DISPLAY = { maxWidth: 1600, quality: 0.82 }

export interface CompressedImage {
  thumb: Blob
  display: Blob
  /** Reduced natural size, e.g. `3/4`. */
  aspectRatio: string
}

export type CompressorReply =
  | { ok: true, image: CompressedImage }
  | { ok: false, error: string }

function aspectRatio(width: number, height: number): string {
  let a = width
  let b = height
  while (b) [a, b] = [b, a % b]
  return `${width / a}/${height / a}`
}

async function encode(bitmap: ImageBitmap, { maxWidth, quality }: typeof THUMB): Promise<Blob> {
  // Never upscale.
  const width = Math.min(maxWidth, bitmap.width)
  const height = Math.max(1, Math.round(bitmap.height * width / bitmap.width))
  const canvas = new OffscreenCanvas(width, height)
  const context = canvas.getContext('2d')
  if (!context) throw new Error('This browser cannot draw images in the background')
  context.imageSmoothingQuality = 'high'
  context.drawImage(bitmap, 0, 0, width, height)

  const blob = await canvas.convertToBlob({ type: 'image/webp', quality })
  // A browser without a WebP encoder silently returns PNG instead.
  if (blob.type !== 'image/webp') {
    throw new Error('This browser cannot create WebP files. Use Chrome, Edge or Firefox.')
  }
  return blob
}

async function compress(file: Blob): Promise<CompressedImage> {
  // `from-image` applies the camera's EXIF rotation before anything is measured.
  const bitmap = await createImageBitmap(file, { imageOrientation: 'from-image' })
  try {
    return {
      thumb: await encode(bitmap, THUMB),
      display: await encode(bitmap, DISPLAY),
      aspectRatio: aspectRatio(bitmap.width, bitmap.height),
    }
  }
  finally {
    // Decoded pixels are large and not reclaimed promptly without this.
    bitmap.close()
  }
}

self.onmessage = async (event: MessageEvent<File>) => {
  let reply: CompressorReply
  try {
    reply = { ok: true, image: await compress(event.data) }
  }
  catch (error) {
    reply = { ok: false, error: error instanceof Error ? error.message : 'Could not read this image' }
  }
  self.postMessage(reply)
}
