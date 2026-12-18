// Pictures made small in the browser: a cover, the small picture a grid
// shows of a photo, a photo as a model reads it.

/**
 * Makes a picture a JPEG no longer than `side` pixels and no heavier than
 * `limit` bytes. `picture` is a Blob; `what` names what it is for, for when
 * it cannot be done. Fails when it is no picture this browser can read.
 */
export async function small(picture, side, limit, what) {
  let bitmap
  try {
    // As the camera held it: a phone's photo says which way is up beside the picture.
    bitmap = await createImageBitmap(picture, { imageOrientation: 'from-image' })
  } catch {
    throw new Error('That file is not a picture this browser can read.')
  }
  const scale = Math.min(1, side / Math.max(bitmap.width, bitmap.height))
  const canvas = document.createElement('canvas')
  canvas.width = Math.max(1, Math.round(bitmap.width * scale))
  canvas.height = Math.max(1, Math.round(bitmap.height * scale))
  const context = canvas.getContext('2d')
  // A JPEG has no see-through parts: what was, is white.
  context.fillStyle = '#fff'
  context.fillRect(0, 0, canvas.width, canvas.height)
  context.drawImage(bitmap, 0, 0, canvas.width, canvas.height)
  bitmap.close?.()
  for (const quality of [0.82, 0.7, 0.55, 0.4, 0.25]) {
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, 'image/jpeg', quality))
    if (blob && blob.size <= limit) return new Uint8Array(await blob.arrayBuffer())
  }
  throw new Error(`That picture cannot be made small enough for ${what}.`)
}
