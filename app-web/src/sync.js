// What every app keeps on this device: the core's replica, stored as the
// core asks to have it stored, and the sync. The notes (notes.js) and the
// logins (vault/vault.js) the tasks (tasks/tasks.js), the contacts (contacts/contacts.js), the books (books/books.js), the recipes (recipes/recipes.js) and the repositories (repos/repos.js) are each a layer of their own on top of this.

import { Replica, Session, sync_status } from './core/mysync_core.js'
import { core, send } from './api.js'
import { setSynced } from './storage.js'

const EDIT_SYNC_DELAY = 1500
const IDLE_SYNC_INTERVAL = 20000

export class Synced extends EventTarget {
  /** @param {{ session: object, records: object, stored: Array, app: string }} options */
  constructor({ session, records, stored, app }) {
    super()
    this.session = session
    /** What the app is called in what the browser keeps: "mysync", "myvault", "mytasks", "mycontacts", "mybooks", "myrecipes", "myrepos". */
    this.app = app
    this.records = records
    /** The session as the core holds it: writes the requests and reads the answers. */
    this.link = new Session(JSON.stringify(session))
    this.replica = new Replica(session.masterKey, JSON.stringify(stored))
    this.syncing = false
    this.again = false
    this.timer = null
    /** 'ok' | 'offline' | 'error' */
    this.connection = 'ok'
    this.problem = ''
    /** Nothing is stored here yet, and no sync has said that this is all there is. */
    this.first = stored.length === 0
    this.writes = Promise.resolve(true)
    this.pending = new Map((records.recovery?.ops ?? []).map(op => [op.key, op]))
    this.backingUp = this.pending.size > 0
    this.atRisk = false
    this.hasDraft = () => false
    this.storageProblem = ''
    /** Set by the interface: writes what is being typed into the replica. */
    this.flush = () => {}
    this.stopped = false
  }

  get unsent() {
    return this.replica.unsent()
  }

  /**
   * What the account holds is still on its way to this browser for the first
   * time: an empty list is not yet an empty account. Not while the server
   * cannot be reached; the status says that instead.
   */
  get fetching() {
    return this.first && !this.storageProblem && this.connection === 'ok'
  }

  /** The sync in a few words, as the core puts it: `{ text, kind }`. */
  get status() {
    const problem = this.connection === 'error' ? this.problem || 'Sync problem' : ''
    return JSON.parse(sync_status(this.unsent, this.syncing, this.fetching, this.connection === 'offline', this.storageProblem || problem))
  }

  /** Every version of an item the server has, as the core's `read` gives them. */
  async versions(id, read) {
    const answer = await this.revisions(id)
    return JSON.parse(core(() => read(answer)))
  }

  /** The server's answer with every version of an item, for the core to read. */
  async revisions(id) {
    // The server gives them a page at a time, newest first. The core joins
    // the pages, so that each version can be told from the one before it
    // across a page's end; a page that failed fails the whole.
    const answers = []
    let request = this.link.history_request(id)
    while (request) {
      const page = await send(request)
      answers.push(page)
      const next = core(() => this.link.next_history_page_request(id, page))
      request = next === 'null' ? null : next
    }
    return core(() => this.link.combine_revision_pages(JSON.stringify(answers)))
  }

  changed() {
    this.persist(true)
    this.emit('change')
    this.syncSoon(EDIT_SYNC_DELAY)
  }

  /** Stores what the core wants stored, one batch after another. */
  persist(localEdit = false) {
    const ops = JSON.parse(this.replica.drain_persist())
    // drain_persist forgets these keys. Keep them until the transaction
    // commits, so a newer cursor can never be saved past a failed batch.
    for (const op of ops) this.pending.set(op.key, op)
    // pagehide may be the last synchronous code this tab runs. Ordinary
    // downloads can be fetched again and need no localStorage space.
    if (localEdit && ops.length) this.backingUp = true
    if (this.backingUp && ops.length) this.backup()
    this.writes = this.writes.then(async () => {
      if (!this.pending.size) return true
      const batch = [...this.pending.values()]
      try {
        await this.records.apply(batch)
      } catch (error) {
        this.storageProblem = `Changes cannot be saved in this browser (${error?.message || error}).`
        this.emit('status')
        return false
      }
      // An edit made during the transaction can replace the same key.
      for (const op of batch) {
        if (this.pending.get(op.key) === op) this.pending.delete(op.key)
      }
      if (this.backingUp) this.backup()
      if (this.storageProblem) {
        this.storageProblem = ''
        this.emit('status')
      }
      return true
    })
    return this.writes
  }

  backup() {
    this.backingUp = this.pending.size > 0
    const saved = this.records.recovery?.replace([...this.pending.values()])
    this.atRisk = this.backingUp && !saved
  }

  start() {
    if (this.pending.size) this.persist()
    const beforeClose = event => {
      try {
        this.flush()
        if (!this.atRisk && !this.hasDraft()) return
      } catch {
        // A failed editor flush also needs the browser's leave warning.
      }
      event.preventDefault()
      if ('BeforeUnloadEvent' in globalThis && event instanceof BeforeUnloadEvent) event.returnValue = true
    }
    window.addEventListener('beforeunload', beforeClose)
    const wake = () => document.visibilityState === 'visible' && this.syncSoon(0)
    document.addEventListener('visibilitychange', wake)
    window.addEventListener('online', wake)
    const interval = setInterval(wake, IDLE_SYNC_INTERVAL)
    this.stop = () => {
      this.stopped = true
      clearTimeout(this.timer)
      clearInterval(interval)
      document.removeEventListener('visibilitychange', wake)
      window.removeEventListener('online', wake)
      window.removeEventListener('beforeunload', beforeClose)
    }
    this.syncSoon(0)
  }

  /** `fetchOnly`: see `syncNow`. */
  syncSoon(delay, fetchOnly = false) {
    if (this.stopped) return
    clearTimeout(this.timer)
    this.timer = setTimeout(() => this.syncNow(fetchOnly), delay)
  }

  /**
   * With `fetchOnly` what the server has that is new is taken in, and
   * nothing that waits here is sent. That is for after the server refused
   * a sync for what it carried, as it does when the account is full: this
   * browser then never hears what other devices did, and an app may have
   * to before it can make room (notes/images.js). 'synced' then says in
   * `more` only whether there is more to fetch, and the pages that are
   * left follow by themselves.
   */
  async syncNow(fetchOnly = false) {
    if (this.stopped) return
    if (this.syncing) {
      this.again = true
      return
    }
    this.syncing = true
    this.emit('status')
    const fetching = this.fetching
    let fetchMore = false
    try {
      this.flush()
      const request = core(() => fetchOnly ? this.link.fetch_request(this.replica) : this.link.sync_request(this.replica))
      // What is about to go out is marked, and the mark is kept before the
      // request leaves: like an edit, at once in the copy that outlasts the
      // tab, and then in storage. Should the tab be closed before the
      // answer, the replica still knows its own change when the server
      // hands it back, and does not take it for another device's. The write
      // is not waited for: storage that is slow must not hold up the sync.
      this.persist(true)
      const response = await send(request)
      // Anything typed while the request was under way belongs to the merge.
      this.flush()
      let outcome
      try {
        outcome = JSON.parse(core(() => this.link.finish_sync(this.replica, response)))
      } catch (error) {
        // Retry local saves even when the network is down.
        if (this.storageProblem) await this.persist()
        // Nothing is lost: every change stays marked as unsent.
        if (error.status === 401) {
          this.emit('signedout')
          return
        }
        this.connection = error.unreachable ? 'offline' : 'error'
        this.problem = error.message
        // The server answered, and would not take the sync: an app may
        // know something to do about that, as where the account is full.
        // Not for a sync that only fetched: an app asks for that one
        // because of a refusal, and is not to be asked in turn.
        if (!error.unreachable && !fetchOnly) this.emit('refused', { status: error.status })
        return
      }
      const stored = this.persist()
      if (!outcome.more) this.first = false
      // The screen takes in what the sync brought before anything else can
      // be typed: a key pressed while the records were being stored would
      // be on a text the replica no longer has, and go with it.
      this.emit('synced', outcome)
      this.connection = 'ok'
      this.problem = ''
      if (!(await stored)) return
      if (outcome.more && fetchOnly) fetchMore = true
      else if (outcome.more) this.again = true
      setSynced(this.app, this.session, Date.now())
    } catch (error) {
      this.connection = 'error'
      this.problem = String(error?.message || error)
    } finally {
      this.syncing = false
      this.emit('status')
      // The lists say it too, where they are empty.
      if (fetching !== this.fetching) this.emit('fetching')
      if (this.again) {
        // A sync that was asked for meanwhile fetches too, and sends.
        this.again = false
        this.syncSoon(0)
      } else if (fetchMore) {
        this.syncSoon(0, true)
      }
    }
  }

  emit(type, detail) {
    this.dispatchEvent(new CustomEvent(type, { detail }))
  }
}
