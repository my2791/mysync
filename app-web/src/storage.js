// What this browser remembers: the session, and the encrypted records the
// core asks to have stored.
//
// The session is the whole site's: the notes, the vault and the account page
// are pages of one site, and signing in to one signs in to all.

const SESSION = 'mysync.session'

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
  unsentKnown[app] = count
  if (count) localStorage.setItem(UNSENT + app, String(count))
  else localStorage.removeItem(UNSENT + app)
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
  return {
    /** All records, as `[[key, value], ...]`. */
    async all() {
      const store = db.transaction('records').objectStore('records')
      const [keys, values] = await Promise.all([request(store.getAllKeys()), request(store.getAll())])
      return keys.map((key, i) => [key, values[i]])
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
        tx.oncomplete = () => resolve()
        tx.onerror = tx.onabort = () => reject(tx.error)
      })
    },
    close() {
      db.close()
    },
  }
}

export function deleteRecords(session, app = 'mysync') {
  return request(indexedDB.deleteDatabase(databaseName(session, app)))
}
