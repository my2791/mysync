// The pictures in a note. The text holds a Markdown image whose address is
// a file's id, ![name](mysync-file:ID); the picture itself is a file in
// Myfiles, attached to the note. So it is encrypted, synced, kept in the
// history and deleted as files are, and the note stays plain text.
import { Files, bufferLimit } from '../files/files.js'

const SHOWN = /^image\/(jpeg|png|gif|webp|avif)$/

/** What a file chooser should offer. */
export const pictureTypes = 'image/jpeg,image/png,image/gif,image/webp,image/avif'

/** The Markdown for a picture: square brackets in its name would end the name early. */
export const pictureMarkdown = (id, name) => `![${name.replace(/\[/g, '(').replace(/\]/g, ')').replace(/\s+/g, ' ').trim()}](mysync-file:${id})`

/**
 * `model` is the notes on this device; `noteId` gives the note that is open.
 *   accepts(file)   whether a file is a picture a note can show
 *   add(file)       stores it, attached to the open note: `{ id, name }`
 *   about(id)       `{ name, version, size }`, or null when there is no such picture
 *   load(id)        an address the browser can show it from
 *   measured(id, width, height)   how large it turned out to be
 *   clear()         lets go of the pictures that were loaded
 */
export function noteImages(model, noteId) {
  const library = new Files(model)
  let files = null
  const loaded = new Map()
  const failures = new Map()
  const forget = () => { files = null }
  model.addEventListener('change', forget)
  model.addEventListener('synced', forget)

  // One reading of the files serves every picture of a note.
  function file(id) {
    files ??= new Map(library.list().map((each) => [each.id, each]))
    const found = files.get(id)
    return found && !found.folder && !found.trashed && found.data && SHOWN.test(found.data.mime) ? found : null
  }

  return {
    accepts: (picture) => SHOWN.test(picture.type),

    async add(picture) {
      const note = noteId()
      if (!note) throw Error('No note is open.')
      if (picture.size > bufferLimit) throw Error('A picture in a note can be 32 MiB at most.')
      const name = picture.name || 'picture'
      const id = await library.upload(picture, '', null, () => {}, [note])
      forget()
      return { id, name }
    },

    // `version` changes when the picture does, and after a failure to load
    // it, so that the next look at the note tries again.
    about(id) {
      const found = file(id)
      return found && { name: found.name, version: `${found.data.key}/${failures.get(id) || 0}`, size: loaded.get(id)?.size }
    },

    load(id) {
      const found = file(id)
      if (!found) return Promise.reject(Error('This picture is no longer available.'))
      const known = loaded.get(id)
      if (known?.key === found.data.key) return known.url
      known?.url.then((url) => URL.revokeObjectURL(url), () => {})
      const entry = { key: found.data.key }
      entry.url = library.read(found.data).then((blob) => URL.createObjectURL(blob))
      entry.url.catch(() => {
        if (loaded.get(id) !== entry) return
        loaded.delete(id)
        failures.set(id, (failures.get(id) || 0) + 1)
      })
      loaded.set(id, entry)
      return entry.url
    },

    // Its room is kept the next time it is drawn.
    measured(id, width, height) {
      const known = loaded.get(id)
      if (known) known.size = { width, height }
    },

    clear() {
      for (const { url } of loaded.values()) url.then((address) => URL.revokeObjectURL(address), () => {})
      loaded.clear()
    },
  }
}
