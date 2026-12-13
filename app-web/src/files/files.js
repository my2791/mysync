import { FileUpload, file_chunk } from '../core/mysync_core.js'

const chunk = 4 * 1024 * 1024
const offline = () => caches.open('mysync-offline-files')

export class Files {
  constructor(model) {
    this.model = model
    this.replica = model.replica
    this.session = model.session
  }

  get stopped() { return this.model.stopped }

  list() {
    return JSON.parse(this.replica.files()).map(({ fields, ...item }) => ({ ...item, ...fields }))
  }

  save(previous, patch) {
    if (this.stopped) throw Error('Session ended')
    const { id = '', updated, conflict, dirty, ...fields } = previous || {}
    const current = id && this.list().find(x => x.id === id)
    if (id && !current) throw Error('File no longer available')
    if (patch.data && current?.dirty) throw Error('Sync the current version before replacing it.')
    if (id && JSON.stringify({ ...previous, dirty: false }) !== JSON.stringify({ ...current, dirty: false }))
      throw Error('This item changed. Reopen it to review the latest version.')
    if (patch.trashed && fields.folder && this.list().some(x => x.parent === id && !x.trashed))
      throw Error('Move the contents out of this folder first.')
    const saved = this.replica.save_file(id, JSON.stringify({ ...fields, ...patch }), Date.now())
    this.model.changed()
    return saved
  }

  history(id) {
    return this.model.versions(id, response => this.replica.file_history(id, response))
  }

  async request(hash, body, signal) {
    if (this.stopped) throw Error('Session ended')
    const response = await fetch(this.session.server + '/v1/objects/' + hash, {
      method: body ? 'POST' : 'GET', body, signal, cache: 'no-store', redirect: 'error',
      headers: { authorization: 'Bearer ' + this.session.token },
    })
    if (!response.ok) throw Error('File storage unavailable or damaged (HTTP ' + response.status + ').')
    return response
  }

  async upload(file, parent, previous, progress, links = []) {
    if (previous?.dirty) throw Error('Sync the current version before replacing it.')
    if (file.size > 128 * 1024 * 1024) throw Error('The current limit is 128 MiB per file.')
    const upload = new FileUpload(file.size, file.type)
    try {
      for (let offset = 0; offset < file.size; offset += chunk) {
        const bytes = await file.slice(offset, offset + chunk).arrayBuffer()
        const sealed = upload.push(new Uint8Array(bytes))
        await this.request(JSON.parse(upload.manifest()).chunks.at(-1), sealed)
        progress(Math.min(offset + chunk, file.size))
      }
      const data = JSON.parse(upload.manifest())
      return this.save(previous, previous ? { data } : { name: file.name, parent, folder: false, data, links })
    } finally {
      upload.free()
    }
  }

  // Cache keys contain ciphertext digests only. No decrypted file enters Cache Storage.
  async read(data, pin = false, signal) {
    const cache = globalThis.caches && await offline()
    if (!cache && pin) throw Error('Offline storage unavailable')
    const parts = []
    const manifest = JSON.stringify(data)
    for (const [index, hash] of data.chunks.entries()) {
      const key = new URL('./offline/' + hash, location.href).href
      const cached = await cache?.match(key)
      signal?.throwIfAborted()
      const bytes = new Uint8Array(await (cached || await this.request(hash, undefined, signal)).arrayBuffer())
      try {
        parts.push(file_chunk(manifest, index, bytes))
      } catch (error) {
        if (cached) await cache.delete(key)
        throw error
      }
      if (pin && !cached) await cache.put(key, new Response(bytes))
    }
    const blob = new Blob(parts, { type: data.mime })
    if (blob.size !== data.size || this.stopped) throw Error('Incomplete download')
    return blob
  }

  async removeOffline(data) {
    const cache = await offline()
    for (const hash of data.chunks) await cache.delete(new URL('./offline/' + hash, location.href))
  }
}
