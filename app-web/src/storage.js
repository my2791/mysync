// What this browser remembers: the session, and the encrypted records the
// core asks to have stored.
//
// The session is the whole site's: the notes, the vault and the account page
// are pages of one site, and signing in to one signs in to all.

const SESSION = 'mysync.session'
export const THEME = 'mysync.theme'
export const FINANCE_CURRENCY = 'myfinance.currency'

export function loadSession() {
  try {
    return JSON.parse(localStorage.getItem(SESSION))
  } catch {
    return null
  }
}

// The sign-in this page goes by, to tell its own changes from another page's.
let mine = loadSession()?.token

export function saveSession(session) {
  mine = session?.token
  localStorage.setItem(SESSION, JSON.stringify(session))
  if (!mine) {
    localStorage.removeItem(THEME)
    localStorage.removeItem(FINANCE_CURRENCY)
  }
}

/**
 * Calls `changed` when another page of the site signs in or out; a page
 * hears nothing of what it stores itself.
 */
export function watchSession(changed) {
  addEventListener('storage', (event) => {
    if (event.key !== SESSION && event.key !== null) return
    if (loadSession()?.token !== mine) changed()
  })
}

// How many changes each app has that the server has not got yet, so that
// signing out anywhere on the site can say what would be lost.
const UNSENT = 'mysync.unsent.'
const unsentKnown = {}

export function setUnsent(app, count) {
  if (unsentKnown[app] === count) return
  try {
    if (count) localStorage.setItem(UNSENT + app, String(count))
    else localStorage.removeItem(UNSENT + app)
    unsentKnown[app] = count
  } catch {
    // A full localStorage must not interrupt an edit or its IndexedDB write.
  }
}

export const unsentIn = (app) => Number(localStorage.getItem(UNSENT + app)) || 0

// When each app last synced with the server from this browser, so that the
// app and the account page can say so. Kept with the account it was for: a
// time from another account is not this one's.
const SYNCED = 'mysync.synced.'
const accountOf = ({ server, username }) => `${username}@${new URL(server).host}`

export function setSynced(app, session, at) {
  localStorage.setItem(SYNCED + app, JSON.stringify({ at, account: accountOf(session) }))
}

/** When `app` last synced for this session's account, in ms; null if not yet in this browser. */
export function syncedIn(app, session) {
  try {
    const known = JSON.parse(localStorage.getItem(SYNCED + app))
    return known?.account === accountOf(session) ? known.at : null
  } catch {
    return null
  }
}

export const forgetSynced = (app) => localStorage.removeItem(SYNCED + app)

// What GitHub and GitLab last said of the repositories, sealed by the core
// with the account's key, so that the repositories app opens with it at once.
const REPOS = 'mysync.repos.cache'
export const loadRepoCache = () => localStorage.getItem(REPOS) || ''
export function saveRepoCache(sealed) {
  try {
    localStorage.setItem(REPOS, sealed)
  } catch {
    // No room for it: it is only a cache.
    localStorage.removeItem(REPOS)
  }
}
export const forgetRepoCache = () => localStorage.removeItem(REPOS)

// The order each list of books was last put in, so that it is in it again
// when the books are opened. It names orders and no book.
const BOOK_ORDERS = 'mysync.books.orders'
export function loadBookOrders() {
  try {
    return JSON.parse(localStorage.getItem(BOOK_ORDERS)) || {}
  } catch {
    return {}
  }
}
export function saveBookOrders(orders) {
  try {
    localStorage.setItem(BOOK_ORDERS, JSON.stringify(orders))
  } catch {
    // No room for it: the order holds until the page is closed.
  }
}
export const forgetBookOrders = () => localStorage.removeItem(BOOK_ORDERS)

// The same for the lists of recipes.
const RECIPE_ORDERS = 'mysync.recipes.orders'
export function loadRecipeOrders() {
  try {
    return JSON.parse(localStorage.getItem(RECIPE_ORDERS)) || {}
  } catch {
    return {}
  }
}
export function saveRecipeOrders(orders) {
  try {
    localStorage.setItem(RECIPE_ORDERS, JSON.stringify(orders))
  } catch {
    // No room for it: the order holds until the page is closed.
  }
}
export const forgetRecipeOrders = () => localStorage.removeItem(RECIPE_ORDERS)

/** Calls `changed` when an app on another page of the site syncs. */
export function watchSynced(changed) {
  addEventListener('storage', (event) => {
    if (event.key === null || event.key.startsWith(SYNCED)) changed()
  })
}

/** When, in a few words: "at 21:30", "yesterday at 21:30", "on 3 Dec at 21:30". */
export function syncedWhen(at, now = new Date()) {
  const then = new Date(at)
  const time = then.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
  const day = (date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime()
  const daysAgo = Math.round((day(now) - day(then)) / 86400000)
  if (daysAgo <= 0) return `at ${time}`
  if (daysAgo === 1) return `yesterday at ${time}`
  const date = then.toLocaleDateString([], { day: 'numeric', month: 'short', year: then.getFullYear() === now.getFullYear() ? undefined : 'numeric' })
  return `on ${date} at ${time}`
}

// Each app has a database of its own: the apps are pages of one site, and so
// share what the browser keeps, but each is a replica of its own.
const databaseName = ({ server, username }, app) => `${app}:${username}@${new URL(server).host}`

const recoveryKey = (session, app) => 'mysync.recovery.' + databaseName(session, app)

// Kept in the same transaction as the records, outside the core's key space.
const COMMITTED = 'web:committed-recovery'

function readBackup(saved) {
  if (!saved) return null
  try {
    const parsed = JSON.parse(saved)
    // The first version of the recovery log stored a bare array.
    const backup = Array.isArray(parsed) ? { id: 'legacy', ops: parsed } : parsed
    if (!backup || typeof backup.id !== 'string' || !backup.id || !Array.isArray(backup.ops)) return null
    for (const op of backup.ops) {
      if (!op || typeof op.key !== 'string' || op.key === COMMITTED) return null
      if (op.value !== null && typeof op.value !== 'string') return null
    }
    return backup
  } catch {
    // A truncated copy must not keep the intact database from opening.
    return null
  }
}

// A tab can disappear before even starting an IndexedDB transaction. Only
// store the core's sealed records and deletions here, never editor contents.
export function recoveryLog(session, app, committed) {
  const key = recoveryKey(session, app)
  let saved = localStorage.getItem(key)
  const backup = readBackup(saved)
  let id = backup?.id
  const ops = id && id !== committed ? backup.ops : []
  const log = {
    get id() { return id },
    ops,
    overlay(entries) {
      if (!ops.length) return entries
      const records = new Map(entries)
      for (const { key, value } of ops) {
        if (value === null) records.delete(key)
        else records.set(key, value)
      }
      return [...records]
    },
    replace(batch) {
      try {
        if (loadSession()?.token !== session.token) return false
        // Another tab may have finished saving our starting copy. An empty
        // slot is available again, but never overwrite a different backup.
        const current = localStorage.getItem(key)
        if (current !== null && current !== saved) return false
        if (batch.length) {
          const nextId = crypto.getRandomValues(new Uint32Array(4)).join('-')
          const next = JSON.stringify({ id: nextId, ops: batch })
          localStorage.setItem(key, next)
          saved = next
          id = nextId
        } else {
          localStorage.removeItem(key)
          saved = null
          id = undefined
        }
        return true
      } catch {
        // Keep the earlier copy and its ID until IndexedDB commits.
        return false
      }
    },
  }
  if (saved && !ops.length) log.replace([])
  else if (id === 'legacy') log.replace(ops)
  return log
}

function request(req) {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result)
    req.onerror = () => reject(req.error)
  })
}

export async function openRecords(session, app = 'mysync') {
  const open = indexedDB.open(databaseName(session, app), 1)
  open.onupgradeneeded = () => open.result.createObjectStore('records')
  const db = await request(open)
  // Signing out removes the database. A page that is still open, or asleep
  // in the background, must not hold that up.
  db.onversionchange = () => db.close()
  let recovery
  // A tab reads the records when it opens, and only then takes the account
  // from the tab that had it (tab.js), which goes on storing what it has
  // until it closes them. `alone` is kept once every tab that had these
  // records open before this one has closed them, or is gone: from then on
  // what is stored is all there is. Each tab holds a lock from when it is
  // granted until it is over, and they are granted in the order asked for.
  // A tab is over when it has closed the records and has its answer for
  // whatever it was sending that they speak of (`hold`).
  let over
  const ended = new Promise((resolve) => { over = resolve })
  const held = new Set()
  const alone = !globalThis.navigator?.locks ? Promise.resolve() : new Promise((resolve) => {
    navigator.locks
      .request(`records:${databaseName(session, app)}`, () => {
        resolve()
        return ended
      })
      .catch(() => {})
  })
  return {
    get recovery() { return recovery },
    alone,
    /**
     * Something under way that the records speak of and that goes on after
     * they are closed, as a chunk of a file on its way to the server: the
     * next tab is not `alone` before it has ended, however it ends.
     */
    hold(work) {
      const kept = Promise.resolve(work).catch(() => {}).finally(() => held.delete(kept))
      held.add(kept)
    },
    /**
     * The records whose key begins with `prefix`, read now, as
     * `[[key, value], ...]`: with what a tab that is gone had not yet
     * stored here, as `all` gives it.
     */
    async read(prefix) {
      const store = db.transaction('records').objectStore('records')
      const range = IDBKeyRange.bound(prefix, prefix + '\uffff')
      const [keys, values, committed] = await Promise.all([
        request(store.getAllKeys(range)), request(store.getAll(range)), request(store.get(COMMITTED)),
      ])
      const records = new Map(keys.map((key, i) => [key, values[i]]))
      const backup = readBackup(localStorage.getItem(recoveryKey(session, app)))
      for (const { key, value } of backup && backup.id !== committed ? backup.ops : []) {
        if (!key.startsWith(prefix)) continue
        if (value === null) records.delete(key)
        else records.set(key, value)
      }
      return [...records]
    },
    /** All records, as `[[key, value], ...]`. */
    async all() {
      const store = db.transaction('records').objectStore('records')
      const [keys, values] = await Promise.all([request(store.getAllKeys()), request(store.getAll())])
      const entries = keys.map((key, i) => [key, values[i]])
      const marker = keys.indexOf(COMMITTED)
      const committed = marker === -1 ? undefined : entries.splice(marker, 1)[0][1]
      recovery = recoveryLog(session, app, committed)
      return recovery.overlay(entries)
    },
    /** Applies `[{key, value}]` in one transaction; a null value removes. */
    apply(ops) {
      return new Promise((resolve, reject) => {
        const tx = db.transaction('records', 'readwrite')
        const store = tx.objectStore('records')
        for (const { key, value } of ops) {
          if (value === null) store.delete(key)
          else store.put(value, key)
        }
        // Even if localStorage was full, this batch includes or supersedes
        // the last successful backup. A crash before cleanup cannot replay it.
        if (recovery?.id) store.put(recovery.id, COMMITTED)
        tx.oncomplete = () => resolve()
        tx.onerror = tx.onabort = () => reject(tx.error)
      })
    },
    close() {
      db.close()
      Promise.all([...held]).then(over)
    },
  }
}

export function deleteRecords(session, app = 'mysync') {
  localStorage.removeItem(recoveryKey(session, app))
  return request(indexedDB.deleteDatabase(databaseName(session, app)))
}
