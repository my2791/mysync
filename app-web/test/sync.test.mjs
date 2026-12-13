import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'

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
    configurable: true, value: { setItem: (key, value) => markers.set(key, value) },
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
