import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'
import { recoveryLog } from '../src/storage.js'

// Replace only the generated WASM bindings. Use the real sync loop, HTTP
// adapter and last-sync marker without needing a Rust build or a browser.
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === './core/mysync_core.js') {
      return { shortCircuit: true, url: new URL('./fake-core.mjs', import.meta.url).href }
    }
    return next(specifier, context)
  },
})
const { Synced } = await import('../src/sync.js')
hooks.deregister()

function setup(t, apply) {
  const markers = new Map()
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true, value: {
      getItem: key => markers.get(key) ?? null,
      setItem: (key, value) => markers.set(key, value),
      removeItem: key => markers.delete(key),
    },
  })
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else delete globalThis.localStorage
  })
  t.mock.method(globalThis, 'fetch', async () => new Response('{}'))
  const client = new Synced({
    session: { username: 'test', server: 'https://example.org' },
    stored: [], app: 'mysync', records: { apply },
  })
  const schedule = t.mock.method(client, 'syncSoon', () => {})
  return { client, markers, schedule }
}

const first = [{ key: 'a', value: 'one' }, { key: 'meta', value: 'cursor1' }]
const second = [{ key: 'b', value: 'two' }, { key: 'meta', value: 'cursor2' }]

test('a failed page cannot mark sync complete or schedule another page', async t => {
  const { client, markers, schedule } = setup(t, async () => { throw Error('quota exceeded') })
  client.replica.ops = first
  client.link.more = true
  await client.syncNow()
  assert.match(client.status.text, /quota exceeded/)
  assert.equal(markers.size, 0)
  assert.equal(schedule.mock.callCount(), 0)
})

test('an empty sync retries a failed batch and clears the warning on commit', async t => {
  const attempts = []
  const { client, markers } = setup(t, async ops => {
    attempts.push(ops)
    if (attempts.length === 1) throw Error('aborted')
  })
  client.replica.ops = first
  await client.syncNow()
  await client.syncNow()
  assert.deepEqual(attempts, [first, first])
  assert.equal(client.status.text, '')
  assert.equal(markers.size, 1)
  await client.persist()
  assert.equal(attempts.length, 2)
})

test('a later cursor commits with all records from an interrupted write', async t => {
  const attempts = []
  const pending = Promise.withResolvers()
  const { client } = setup(t, ops => {
    attempts.push(ops)
    if (attempts.length === 1) return pending.promise
  })
  client.replica.ops = first
  client.persist()
  await Promise.resolve()
  client.replica.ops = second
  const done = client.persist()
  assert.equal(attempts.length, 1)
  pending.reject(Error('transaction aborted'))
  await done
  assert.equal(attempts.length, 2)
  assert.deepEqual(Object.fromEntries(attempts[1].map(op => [op.key, op.value])),
    { a: 'one', b: 'two', meta: 'cursor2' })
})

test('repeated failures preserve the latest edit and deletion for each key', async t => {
  let attempts = 0
  let saved
  const { client } = setup(t, ops => {
    if (++attempts <= 2) throw Error('storage full')
    saved = ops
  })
  client.replica.ops = first
  await client.persist()
  client.replica.ops = [...second, { key: 'a', value: 'edited' }]
  await client.persist()
  client.replica.ops = [{ key: 'b', value: null }]
  await client.persist()
  assert.deepEqual(saved, [{ key: 'a', value: 'edited' }, second[1], { key: 'b', value: null }])
})

test('local writes can recover while the server is offline', async t => {
  const attempts = []
  const { client, markers } = setup(t, async ops => {
    attempts.push(ops)
    if (attempts.length === 1) throw Error('quota exceeded')
  })
  client.replica.ops = first
  await client.persist()
  client.link.finish_sync = () => { throw Object.assign(Error('offline'), { unreachable: true }) }
  await client.syncNow()
  assert.deepEqual(attempts, [first, first])
  assert.equal(client.status.text, '')
  assert.equal(client.connection, 'offline')
  assert.equal(markers.size, 0)
})

test('the next page waits for a successful commit', async t => {
  const transaction = Promise.withResolvers()
  const { client, schedule, markers } = setup(t, () => transaction.promise)
  client.replica.ops = first
  client.link.more = true
  const merged = new Promise(resolve => client.addEventListener('synced', resolve, { once: true }))
  const done = client.syncNow()
  await merged
  assert.equal(schedule.mock.callCount(), 0)
  assert.equal(markers.size, 0)
  transaction.resolve()
  await done
  assert.equal(schedule.mock.callCount(), 1)
  assert.equal(markers.size, 1)
})

test('what a sync is about to send is in the recovery copy before the request leaves', async t => {
  const writing = Promise.withResolvers()
  const { client } = setup(t, () => writing.promise)
  const log = () => recoveryLog(client.session, client.app)
  client.records.recovery = log()
  // The edit is stored already. Starting the sync marks what goes out, and
  // storage is slow to take the record with the mark.
  client.link.sync_request = replica => {
    replica.ops = first
    return JSON.stringify({ url: 'https://example.org/sync' })
  }
  const done = client.syncNow()
  assert.deepEqual(log().ops, first, 'a tab closed now still knows what it sent')
  writing.resolve()
  await done
  assert.equal(await client.writes, true)
  assert.deepEqual(log().ops, [])
})

test('reopening replays sealed edits and deletions before a successful retry', async t => {
  const { client } = setup(t, async () => { throw Error('disk full') })
  const log = () => recoveryLog(client.session, client.app)
  client.records.recovery = log()
  const ops = [first[0], { key: 'old', value: null }]
  client.replica.ops = ops
  client.changed()
  assert.deepEqual(log().ops, ops, 'backup exists synchronously')
  assert.equal(await client.writes, false)
  const recovery = log()
  const stored = recovery.overlay([['old', 'deleted'], ['other', 'kept']])
  assert.deepEqual(stored, [['other', 'kept'], ['a', 'one']])
  let committed
  const reopened = new Synced({
    session: client.session, app: client.app, stored,
    records: { recovery, apply: async batch => { committed = batch } },
  })
  await reopened.persist()
  assert.deepEqual(committed, ops)
  assert.deepEqual(log().ops, [])
})

test('an earlier commit cannot clear a newer edit to the same record', async t => {
  const writing = Promise.withResolvers()
  const { client } = setup(t, ops => {
    if (ops[0].value === 'one') return writing.promise
    throw Error('aborted')
  })
  const log = () => recoveryLog(client.session, client.app)
  client.records.recovery = log()
  client.replica.ops = [first[0]]
  client.changed()
  await Promise.resolve()
  const newer = [{ key: 'a', value: 'updated' }]
  client.replica.ops = newer
  client.changed()
  writing.resolve()
  await client.writes
  assert.deepEqual(log().ops, newer)
})

test('recovery stays with its app and account and respects sign-out and tab takeover', t => {
  const { client } = setup(t)
  const session = { ...client.session, token: 'active' }
  localStorage.setItem('mysync.session', JSON.stringify(session))
  const old = recoveryLog(session, client.app)
  assert.ok(old.replace(first))
  assert.deepEqual(recoveryLog(session, 'myvault').ops, [])
  assert.deepEqual(recoveryLog({ ...session, username: 'other' }, client.app).ops, [])
  const current = recoveryLog(session, client.app)
  assert.ok(current.replace(second))
  assert.equal(old.replace([]), false)
  assert.deepEqual(recoveryLog(session, client.app).ops, second)
  localStorage.removeItem('mysync.session')
  assert.equal(current.replace(first), false)
})

test('warn before leaving an unprotected edit or dirty form and stop warning after commit', async t => {
  const writing = Promise.withResolvers()
  const { client } = setup(t, () => writing.promise)
  client.records.recovery = recoveryLog(client.session, client.app)
  t.mock.method(localStorage, 'setItem', () => { throw Error('quota exceeded') })
  globalThis.window = new EventTarget()
  globalThis.document = new EventTarget()
  t.after(() => {
    client.stop()
    delete globalThis.window
    delete globalThis.document
  })
  const leave = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }))
  client.start()
  assert.ok(leave())
  client.hasDraft = () => true
  assert.equal(leave(), false)
  client.hasDraft = () => false
  client.flush = () => client.changed()
  client.replica.ops = first
  assert.equal(leave(), false)
  writing.resolve()
  await client.writes
  assert.ok(leave())
})

test('damaged recovery data cannot block startup or replace good records', t => {
  const { client, markers } = setup(t)
  const log = () => recoveryLog(client.session, client.app)
  assert.ok(log().replace(first))
  const [key] = markers.keys()
  const disk = [['a', 'committed']]
  for (const bad of ['{', 'null', '{}', '[null]', '{"id":"x","ops":[{"key":"a"}]}']) {
    markers.set(key, bad)
    const reopened = log()
    assert.deepEqual(reopened.overlay(disk), disk)
    assert.deepEqual(reopened.ops, [])
    assert.ok(reopened.replace(second))
    assert.deepEqual(log().ops, second)
  }
})

test('a failed backup replacement cannot undo a newer committed edit', t => {
  const { client } = setup(t)
  const log = committed => recoveryLog(client.session, client.app, committed)
  const writer = log()
  assert.ok(writer.replace(first))
  t.mock.method(localStorage, 'setItem', () => { throw Error('quota exceeded') })
  assert.equal(writer.replace([{ key: 'a', value: 'newer' }]), false)
  // Before the transaction commits the earlier backup is still useful.
  assert.deepEqual(log().ops, first)
  // After commit, simulate a crash before localStorage cleanup.
  const reopened = log(writer.id)
  const disk = [['a', 'newer'], ['meta', 'cursor2']]
  assert.deepEqual(reopened.overlay(disk), disk)
  assert.deepEqual(reopened.ops, [])
})

test('a new tab can resume backups after the previous tab clears its copy', t => {
  const { client } = setup(t)
  const log = () => recoveryLog(client.session, client.app)
  const previous = log()
  assert.ok(previous.replace(first))
  const current = log()
  assert.ok(previous.replace([]))
  assert.ok(current.replace(second))
  assert.deepEqual(log().ops, second)
  assert.equal(previous.replace(first), false)
  assert.deepEqual(log().ops, second)
})

test('an earlier array-format backup remains recoverable after the update', t => {
  const { client, markers } = setup(t)
  const log = () => recoveryLog(client.session, client.app)
  assert.ok(log().replace(first))
  const [key] = markers.keys()
  markers.set(key, JSON.stringify(second))
  assert.deepEqual(log().ops, second)
  assert.deepEqual(log().ops, second)
})
