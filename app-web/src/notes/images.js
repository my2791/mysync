// The pictures in a note. The text holds a Markdown image whose address is
// a file's id, ![name](mysync-file:ID); the picture itself is a file in
// Myfiles, attached to the note. So it is encrypted, synced, kept in the
// history and deleted as files are, and the note stays plain text.
import { FileUpload } from '../core/mysync_core.js'
import { core } from '../api.js'
import { Files, bufferLimit } from '../files/files.js'

const SHOWN = /^image\/(jpeg|png|gif|webp|avif)$/
// How much is sealed and sent at a time, as for any file.
const CHUNK = 4 * 1024 * 1024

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
  // Shared with the attach dialog, whose uploads sit in the same copy of
  // the account: what any of them left on the server is asked about here.
  const library = Files.of(model)
  let files = null
  const loaded = new Map()
  const failures = new Map()
  const forget = () => { files = null }
  model.addEventListener('change', forget)
  model.addEventListener('synced', forget)
  // What a picture that stopped on its way left on the server is asked to
  // be removed: after a sync that left nothing to fetch, which is also the
  // first one after this page was closed in the middle of a picture, and
  // when the server refuses a sync, as it does when the account is full
  // and what was left may be what fills it.
  const left = () => JSON.parse(model.replica.file_removals()).length
  // Says whether the server made room.
  async function reclaim() {
    const before = left()
    await library.removeDeleted()
    const made = !model.stopped && left() < before
    // What waited for that room is sent at once.
    if (made && model.replica.unsent() > 0) model.syncSoon(0)
    return made
  }
  model.addEventListener('synced', (event) => {
    if (!event.detail?.more) reclaim()
  })
  model.addEventListener('refused', async ({ detail }) => {
    // The server answers again: a try that found it unreachable is no reason to wait.
    if (Number.isFinite(library.removeAfter)) library.removeAfter = 0
    if (await reclaim()) return
    // Still there, and the server has no room (507). It
    // removes nothing for a device that has not seen all of the account
    // (409), and another device has changed it meanwhile; the sync that
    // would show this browser what changed is the very one the server
    // refuses, for what it carries. So what is new is fetched and nothing
    // sent. The removal follows that sync as it follows any, and then
    // what waits here is sent. A sync that only fetches is not answered
    // with 'refused': nothing here asks for one a second time.
    if (detail?.status !== 507 || model.stopped) return
    if (left() && Date.now() >= (library.removeAfter ?? 0)) model.syncSoon(0, true)
  })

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
      const upload = new FileUpload(BigInt(picture.size), picture.type)
      // What is sent is written down first, and stored: chunks that end up
      // with no file (the server is full, the connection drops, the page
      // is closed) are on the server all the same, counted toward the
      // account's limit, and only this record lets it be asked to remove
      // them. Books keep their photos the same way (books.js).
      const sending = core(() => model.replica.begin_upload())
      let kept = false
      try {
        for (let offset = 0; offset < picture.size; offset += CHUNK) {
          const sealed = upload.push(new Uint8Array(await picture.slice(offset, offset + CHUNK).arrayBuffer()))
          if (model.stopped) throw Error('Session ended')
          core(() => model.replica.upload_sends(sending, upload.last_hash()))
          if (!(await model.persist())) throw Error(`${model.storageProblem || 'Changes cannot be saved in this browser.'} A picture is not sent while that is so.`)
          await library.request(upload.last_hash(), sealed)
        }
        const id = library.save(null, { name, parent: '', folder: false, data: JSON.parse(upload.manifest()), links: [note] })
        kept = true
        forget()
        return { id, name }
      } finally {
        upload.free()
        model.replica.end_upload(sending, kept)
        if (!model.stopped) {
          model.persist()
          // Asked at once where the server can be: what it kept of this counts toward the account's limit.
          if (!kept) library.removeDeleted()
        }
      }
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
      // A version put in its place in Files may be any size: what could
      // not be added to a note is not fetched to be shown in one either.
      if (found.data.size > bufferLimit) return Promise.reject(Error('larger than 32 MiB'))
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
