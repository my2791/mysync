// What this browser remembers: which account was last used, and the encrypted
// records the core asks to have stored. The bearer token and account key last
// only for the tab's page session; active pages share them directly in memory.

const SESSION = 'mysync.session'
const SESSION_REVISION = 'mysync.session-revision'
const SESSION_CHANNEL = 'mysync.session-memory'

const readJSON = (storage, key) => {
  try {
    return JSON.parse(storage?.getItem(key))
  } catch {
    return null
  }
}

function accountIn(session) {
  if (typeof session?.server !== 'string' || typeof session?.username !== 'string') return null
  return { server: session.server, username: session.username }
}

const completeSession = (session) =>
  accountIn(session) && typeof session.token === 'string' && session.token && typeof session.masterKey === 'string' && session.masterKey

function rememberedAccount() {
  try {
    return accountIn(readJSON(globalThis.localStorage, SESSION))
  } catch {
    return null
  }
}

function currentRevision() {
  try {
    return globalThis.localStorage?.getItem(SESSION_REVISION)
  } catch {
    return null
  }
}

function newRevision() {
  try {
    return crypto.getRandomValues(new Uint32Array(4)).join('-')
  } catch {
    return `${Date.now()}-${Math.random()}`
  }
}

// Old releases put the complete session here. Retain only its non-secret
// account hint; an upgrade must not turn that persistent copy into a login.
function scrubPersistentSession() {
  const account = rememberedAccount()
  const clean = account && JSON.stringify(account)
  try {
    const saved = globalThis.localStorage?.getItem(SESSION)
    if (saved !== clean) {
      globalThis.localStorage?.removeItem(SESSION)
      if (clean) globalThis.localStorage?.setItem(SESSION, clean)
    }
    if (!currentRevision()) globalThis.localStorage?.setItem(SESSION_REVISION, newRevision())
  } catch {
    // Storage can be unavailable; without it, no session is restored.
  }
}

scrubPersistentSession()

function transientSession() {
  try {
    const saved = readJSON(globalThis.sessionStorage, SESSION)
    if (saved?.revision !== currentRevision() || !completeSession(saved.session)) return null
    return saved
  } catch {
    return null
  }
}

function storeHere(session, revision) {
  const account = accountIn(session)
  if (!account || typeof revision !== 'string' || !revision) return false
  try {
    if (completeSession(session)) globalThis.sessionStorage?.setItem(SESSION, JSON.stringify({ revision, session }))
    else globalThis.sessionStorage?.removeItem(SESSION)

    // Remove first so a failed write cannot leave credentials from an older
    // release behind. Only the account hint and an opaque revision persist.
    globalThis.localStorage?.removeItem(SESSION)
    globalThis.localStorage?.setItem(SESSION, JSON.stringify(account))
    globalThis.localStorage?.setItem(SESSION_REVISION, revision)
    return true
  } catch {
    try {
      globalThis.localStorage?.removeItem(SESSION)
      globalThis.sessionStorage?.removeItem(SESSION)
    } catch {}
    return false
  }
}

export function loadSession() {
  return transientSession()?.session || rememberedAccount()
}

function openSessionChannel() {
  try {
    return typeof window !== 'undefined' && 'BroadcastChannel' in window
      ? new window.BroadcastChannel(SESSION_CHANNEL)
      : null
  } catch {
    return null
  }
}

const channel = openSessionChannel()
const watchers = new Set()
const waiting = new Set()

function settleWaiting() {
  for (const settle of waiting) settle(loadSession())
  waiting.clear()
}

if (channel) {
  channel.onmessage = ({ data }) => {
    if (data?.type === 'request') {
      const held = transientSession()
      if (held) channel.postMessage({ type: 'offer', ...held })
      return
    }
    if (data?.type !== 'offer' && data?.type !== 'replace') return
    const before = transientSession()?.revision
    const session = completeSession(data.session) ? data.session : accountIn(data.session)
    if (!session || !storeHere(session, data.revision)) return
    settleWaiting()
    if (data.type === 'replace' && data.revision !== before) {
      for (const changed of watchers) changed()
    }
  }
}

export function saveSession(session) {
  const account = accountIn(session)
  if (!account) throw new TypeError('A session needs a server and username')
  if ((session.token !== undefined || session.masterKey !== undefined) && !completeSession(session)) {
    throw new TypeError('An active session needs both its token and master key')
  }
  const kept = completeSession(session) ? session : account
  const revision = newRevision()
  if (!storeHere(kept, revision)) return
  channel?.postMessage({ type: 'replace', revision, session: kept })
}

/** Restores a session from another active page, or only the remembered account. */
export function restoreSession() {
  const session = loadSession()
  if (session?.token || !channel) return Promise.resolve(session)
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      waiting.delete(settle)
      resolve(loadSession())
    }, 100)
    const settle = (restored) => {
      clearTimeout(timer)
      resolve(restored)
    }
    waiting.add(settle)
    channel.postMessage({ type: 'request' })
  })
}

/**
 * Calls `changed` when another page of the site signs in or out; a page
 * hears nothing of what it stores itself.
 */
export function watchSession(changed) {
  watchers.add(changed)
  if (channel) return
  addEventListener('storage', (event) => {
    if (event.key !== SESSION_REVISION && event.key !== null) return
    try { globalThis.sessionStorage?.removeItem(SESSION) } catch {}
    changed()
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
  return {
    get recovery() { return recovery },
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
    },
  }
}

export function deleteRecords(session, app = 'mysync') {
  localStorage.removeItem(recoveryKey(session, app))
  return request(indexedDB.deleteDatabase(databaseName(session, app)))
}
