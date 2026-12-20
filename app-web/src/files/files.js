import { FileUpload, FileDownload } from '../core/mysync_core.js'
import { core, encrypted, send } from '../api.js'

export const bufferLimit = 32 * 1024 * 1024
const chunk = 4 * 1024 * 1024
const offline = () => caches.open('mysync-offline-files')

const shared = new WeakMap()

export class Files {
  constructor(model) {
    this.model = model
    this.replica = model.replica
    this.session = model.session
    this.knowUploads()
  }

  // A tab reads the records when it opens, and the tab that had the
  // account then may have been in the middle of an upload. This tab's copy
  // lists that upload as one that stopped; the other tab may since have
  // made a file of it, which this one has never seen and the server has
  // not got yet. Asking the server to remove what the list names would
  // then remove that file's data. So nothing an upload's list names is
  // asked to be removed before the other tab has stored all it had and
  // this one has taken the lists from there (`alone` in storage.js,
  // `adopt_uploads` in the core). Until then such a list waits; the files
  // deleted for good do not.
  knowUploads() {
    const records = this.model.records
    if (typeof records?.read !== 'function') {
      this.uploadsKnown = true
      return
    }
    const know = async () => {
      await records.alone
      // What this tab itself has to store is part of what is stored.
      await this.model.writes
      if (this.stopped) return
      const stored = await records.read('removal:')
      if (this.stopped) return
      core(() => this.replica.adopt_uploads(JSON.stringify(stored)))
      this.model.persist()
      this.uploadsKnown = true
      // What was passed over meanwhile is asked about now.
      if (this.uploadsWaited) this.reclaim()
    }
    // Storage that cannot be read now: asked again with the next removal.
    this.knowing = know().catch(() => { this.knowing = null })
  }

  // The one that the parts of an app share: the attach dialog and, in
  // Notes, the pictures. What uploads left on the server is then asked
  // about once at a time, whichever of them asks.
  static of(model) {
    if (!shared.has(model)) shared.set(model, new Files(model))
    return shared.get(model)
  }

  get stopped() { return this.model.stopped }

  list() {
    return JSON.parse(this.replica.files()).map(({ fields, ...item }) => ({ ...item, ...fields }))
  }

  manifest(data) {
    return data.chunks ? data : JSON.parse(this.replica.file_manifest(data.id, data.key))
  }

  save(previous, patch) {
    if (this.stopped) throw Error('Session ended')
    const { id = '', updated, conflict, dirty, ...fields } = previous || {}
    const current = id && this.list().find(x => x.id === id)
    if (id && !current) throw Error('File no longer available')
    if (patch.data && current?.dirty) throw Error('Sync the current version before replacing it.')
    if (id && JSON.stringify({ ...previous, dirty: false }) !== JSON.stringify({ ...current, dirty: false }))
      throw Error('This item changed. Reopen it to review the latest version.')
    if (fields.data && !patch.data) fields.data = this.manifest(fields.data)
    const saved = this.replica.save_file(id, JSON.stringify({ ...fields, ...patch }), Date.now())
    this.model.changed()
    return saved
  }

  deleteBinned(item) {
    if (this.stopped) throw Error('Session ended')
    this.replica.delete_binned_file(item.id, Date.now())
    this.model.changed()
  }

  emptyBin() {
    if (this.stopped) throw Error('Session ended')
    this.replica.empty_file_bin(Date.now())
    this.model.changed()
  }

  // The server keeps a file's encrypted data until a device names the
  // chunks, which only a device can read. Ask once it has the deletion: an
  // edit made on another device wins over a deletion, and keeps the data.
  async removeDeleted() {
    // Asked while it is at it, it goes once more after: what came since, a
    // sync or an upload that stopped, is not in what it set out to do.
    if (this.removing) this.removeAgain = true
    if (this.removing || this.stopped || Date.now() < (this.removeAfter ?? 0)) return
    this.removing = true
    try {
      if (!this.uploadsKnown && !this.knowing) this.knowUploads()
      for (const id of JSON.parse(this.replica.file_removals())) {
        // See `knowUploads`.
        if (!this.uploadsKnown && id.startsWith('upload-')) {
          this.uploadsWaited = true
          continue
        }
        const history = await this.model.revisions(id)
        const link = this.model.link
        const requests = JSON.parse(core(() => link.file_removal_requests(this.replica, id, history)))
        const answers = []
        for (const request of requests) {
          if (this.stopped) return
          const answer = await send(JSON.stringify(request))
          answers.push(answer)
          const { status } = JSON.parse(answer)
          if (status < 200 || status >= 300) break
        }
        if (this.stopped) return
        // A server from before it could remove data: leave it until the app is opened again.
        if (!core(() => link.finish_file_removal(this.replica, id, JSON.stringify(answers)))) {
          this.removeAfter = Infinity
          return
        }
      }
    } catch {
      // Unreachable or failing: the files stay listed for a later try.
      this.removeAfter = Date.now() + 5 * 60 * 1000
    } finally {
      this.removing = false
      if (!this.stopped) this.model.persist()
      if (this.removeAgain) {
        this.removeAgain = false
        this.removeDeleted()
      }
    }
  }

  // Asks the server to remove what it can, and says whether that made
  // room. What waited for the room is then sent at once.
  async reclaim() {
    const waiting = () => JSON.parse(this.replica.file_removals()).length
    const before = waiting()
    await this.removeDeleted()
    const made = !this.stopped && waiting() < before
    if (made && this.replica.unsent() > 0) this.model.syncSoon(0)
    return made
  }

  // For when the server answered a sync and would not take it (`status`),
  // as it does when the account is full. What an upload that stopped left
  // there may be what fills it, and nothing here syncs until that is gone:
  // so the server is asked now, and not only after a sync that worked.
  //
  // Where that leaves it there, and the server has no room (507): it
  // removes nothing for a device that has not seen all of the account
  // (409), and another device may have changed it meanwhile. The sync that
  // would show this browser what changed is the very one the server
  // refuses, for what it carries. So what is new is fetched and nothing
  // sent; the removal follows that sync as it follows any, and then what
  // waits here is sent. A sync that only fetches is not answered with
  // 'refused': nothing here asks for one a second time. The pictures of
  // the notes do the same (notes/images.js).
  async reclaimAfterRefusal(status) {
    if (this.stopped) return
    // The server answers again: a try that found it unreachable is no reason to wait.
    if (Number.isFinite(this.removeAfter)) this.removeAfter = 0
    if (await this.reclaim()) return
    if (status !== 507 || this.stopped) return
    const left = JSON.parse(this.replica.file_removals()).length
    if (left && Date.now() >= (this.removeAfter ?? 0)) this.model.syncSoon(0, true)
  }

  /**
   * Has the server remove what uploads left and what the files deleted
   * for good had, whenever it can: after a sync that left nothing to
   * fetch, which is also the first one after the page was closed in the
   * middle of an upload, and when the server refuses a sync. Once for a
   * model.
   */
  tidy() {
    this.model.addEventListener('synced', (event) => { if (!event.detail?.more) this.reclaim() })
    this.model.addEventListener('refused', ({ detail }) => this.reclaimAfterRefusal(detail?.status))
  }

  history(id) {
    return this.model.versions(id, response => this.replica.file_history(id, response))
  }

  // A chunk on its way to the server when another tab takes the account
  // over arrives there all the same, later. That tab is to ask what the
  // server has of an upload only once this one has its answer: asked
  // before, the server would find nothing of the chunk, and keep it for
  // good when it comes (`hold` in storage.js).
  request(hash, body, signal) {
    const answer = this.exchange(hash, body, signal)
    if (body) this.model.records?.hold?.(answer)
    return answer
  }

  async exchange(hash, body, signal) {
    // Object writes are idempotent. Retry the same sealed bytes and digest.
    for (let attempt = 0; ; attempt++) {
      signal?.throwIfAborted()
      if (this.stopped) throw Error('Session ended')
      if (!encrypted(this.session.server)) throw Error('The server’s address is not encrypted (http://), so nothing is sent to it.')
      try {
        const response = await fetch(this.session.server + '/v1/objects/' + hash, {
          method: body ? 'POST' : 'GET', body, signal, cache: 'no-store', redirect: 'error',
          headers: { authorization: 'Bearer ' + this.session.token },
        })
        if (response.ok) return body ? undefined : await response.arrayBuffer()
        if (attempt >= 3 || ![408, 429, 500, 502, 503, 504].includes(response.status))
          throw Error('File storage unavailable or damaged (HTTP ' + response.status + ').')
      } catch (error) {
        if (attempt >= 3 || !(error instanceof TypeError) || signal?.aborted) throw error
      }
      await new Promise(resolve => setTimeout(resolve, 500 * 2 ** attempt))
    }
  }

  async upload(file, parent, previous, progress, links = []) {
    if (this.stopped) throw Error('Session ended')
    if (previous?.dirty) throw Error('Sync the current version before replacing it.')
    if (file.size > 256 * 1024 ** 3) throw Error('The limit is 256 GiB per file.')
    const upload = new FileUpload(BigInt(file.size), file.type)
    // The chunks are sent before there is a file to name them. One that is
    // sent is written down first, and stored: chunks that end up with no
    // file (the server is full, the connection drops, the file changed
    // meanwhile, the page is closed) are on the server all the same, and
    // it is asked to remove them. The core keeps what is stored for a
    // chunk small, however large the file: see `begin_upload` there.
    let sending
    let kept = false
    try {
      sending = core(() => this.replica.begin_upload())
      for (let offset = 0; offset < file.size; offset += chunk) {
        const bytes = await file.slice(offset, offset + chunk).arrayBuffer()
        const sealed = upload.push(new Uint8Array(bytes))
        if (this.stopped) throw Error('Session ended')
        core(() => this.replica.upload_sends(sending, upload.last_hash()))
        // Not sent unless that is stored: a chunk the server took and this
        // browser has no record of could never be asked to be removed.
        if (!(await this.model.persist()))
          throw Error((this.model.storageProblem || 'Changes cannot be saved in this browser.') + ' A file is not sent while that is so.')
        await this.request(upload.last_hash(), sealed)
        progress(Math.min(offset + chunk, file.size))
      }
      const data = JSON.parse(upload.manifest())
      const saved = this.save(previous, previous ? { data } : { name: file.name, parent, folder: false, data, links })
      kept = true
      return saved
    } finally {
      upload.free()
      if (sending) {
        this.replica.end_upload(sending, kept)
        if (!this.stopped) {
          this.model.persist()
          // Asked at once where the server can be: what it kept of this counts toward the account's limit.
          if (!kept) this.removeDeleted()
        }
      }
    }
  }

  // Await each write before fetching the next chunk. Pinning verifies
  // the same stream without retaining plaintext. With `pin: 'try'` the
  // sealed chunks are kept for offline use where the browser has room, and
  // the stream goes on where it has none. Resolves to `{ kept }`: whether
  // every chunk is in this browser now.
  async stream(data, { pin = false, signal, write } = {}) {
    const trying = pin === 'try'
    let cache = null
    try {
      cache = globalThis.caches ? await offline() : null
    } catch (error) {
      if (!trying) throw error
    }
    if (!cache && pin && !trying) throw Error('Offline storage unavailable')
    let kept = !!cache
    data = this.manifest(data)
    const reader = new FileDownload(JSON.stringify(data))
    let count = 0
    try {
      for (const [index, hash] of data.chunks.entries()) {
        const key = new URL('./offline/' + hash, location.href).href
        const cached = await (trying ? cache?.match(key).catch(() => undefined) : cache?.match(key))
        signal?.throwIfAborted()
        if (this.stopped) throw Error('Session ended')
        const bytes = new Uint8Array(cached ? await cached.arrayBuffer() : await this.request(hash, undefined, signal))
        let plain
        try {
          plain = reader.read(index, bytes)
        } catch (error) {
          if (cached) await cache.delete(key).catch(() => {})
          throw error
        }
        if (this.stopped) throw Error('Session ended')
        if (cache && pin && !cached) {
          // A browser that is out of room refuses: what was read is good all the same.
          if (trying) await cache.put(key, new Response(bytes)).catch(() => { kept = false })
          else await cache.put(key, new Response(bytes))
        } else if (!cached) kept = false
        count += plain.length
        await write?.(plain, count)
      }
      if (count !== data.size || this.stopped) throw Error('Incomplete download')
      return { kept }
    } finally {
      reader.free()
    }
  }

  async read(data, signal) {
    if (data.size > 128 * 1024 ** 2) throw Error('File too large to open in memory.')
    const parts = []
    await this.stream(data, { signal, write: bytes => parts.push(bytes) })
    return new Blob(parts, { type: data.mime })
  }

  async downloadTo(data, output, progress, signal) {
    try {
      await this.stream(data, { signal, write: async (bytes, count) => {
        await output.write(bytes)
        progress(count)
      } })
      await output.close()
    } catch (error) {
      await output.abort().catch(() => {})
      throw error
    }
  }

  async removeOffline(data) {
    const cache = await offline()
    for (const hash of this.manifest(data).chunks) await cache.delete(new URL('./offline/' + hash, location.href))
  }
}
