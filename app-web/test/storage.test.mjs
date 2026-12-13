import assert from 'node:assert/strict'
import { after, test } from 'node:test'

function memoryStorage(entries = []) {
  const values = new Map(entries)
  return {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, String(value)),
    removeItem: (key) => values.delete(key),
    values,
  }
}

const active = {
  server: 'https://example.org',
  username: 'davide',
  token: 'bearer-secret',
  masterKey: 'account-key-secret',
}
const account = { server: active.server, username: active.username }
const previousLocal = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
const previousSession = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage')
const local = memoryStorage([['mysync.session', JSON.stringify(active)]])
const transient = memoryStorage()
Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: local })
Object.defineProperty(globalThis, 'sessionStorage', { configurable: true, value: transient })

const { loadSession, saveSession } = await import('../src/storage.js')

after(() => {
  if (previousLocal) Object.defineProperty(globalThis, 'localStorage', previousLocal)
  else delete globalThis.localStorage
  if (previousSession) Object.defineProperty(globalThis, 'sessionStorage', previousSession)
  else delete globalThis.sessionStorage
})

test('an old persistent session is reduced to its account hint', () => {
  assert.deepEqual(JSON.parse(local.getItem('mysync.session')), account)
  assert.deepEqual(loadSession(), account)
  assert.ok(!JSON.stringify([...local.values]).includes(active.token))
  assert.ok(!JSON.stringify([...local.values]).includes(active.masterKey))
})

test('an active session remains available only to the page session', () => {
  saveSession(active)
  assert.deepEqual(JSON.parse(local.getItem('mysync.session')), account)
  assert.deepEqual(loadSession(), active)
  assert.deepEqual(JSON.parse(transient.getItem('mysync.session')).session, active)
  assert.ok(!JSON.stringify([...local.values]).includes(active.token))
  assert.ok(!JSON.stringify([...local.values]).includes(active.masterKey))
})

test('ending the page session requires another password unlock', () => {
  saveSession(active)
  transient.removeItem('mysync.session')
  assert.deepEqual(loadSession(), account)
  assert.equal(loadSession().token, undefined)
  assert.equal(loadSession().masterKey, undefined)
})

test('signing out removes the transient credentials', () => {
  saveSession(active)
  saveSession(account)
  assert.equal(transient.getItem('mysync.session'), null)
  assert.deepEqual(loadSession(), account)
})
