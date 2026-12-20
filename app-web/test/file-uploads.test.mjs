// What an upload of a file that stopped left on the server
// (src/files/files.js), with the real core, the real sync loop and a
// server that is a function. Run after scripts/build-web.sh.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import init, { Replica, Session } from '../src/core/mysync_core.js'
import { send } from '../src/api.js'
import { Files } from '../src/files/files.js'
import { Synced } from '../src/sync.js'

await init({ module_or_path: readFileSync(new URL('../src/core/mysync_core_bg.wasm', import.meta.url)) })
globalThis.location = new URL('https://example.invalid/files/')
const chunk = 4 * 1024 * 1024
const session = { server: 'https://example.invalid', username: 'ann', token: 'token', masterKey: Buffer.alloc(32, 1).toString('base64url') }
const pause = (time) => new Promise((resolve) => setTimeout(resolve, time))
const until = async (done, what) => {
  for (let waited = 0; !done() && waited < 5000; waited += 10) await pause(10)
  assert.ok(done(), what)
}
const source = (count, fill) => ({
  size: count * chunk, name: `file${fill}.bin`, type: '',
  slice: (start, end) => new Blob([Buffer.alloc(Math.min(end, count * chunk) - start, fill)]),
})

// An account on a server with the real one's rules for a sync and for a
// removal (store.rs: `sync`, `queue_removals`), as far as these tests go.
// With `full`, it has room for what a sync carries only while it keeps no
// chunk. `chunkArrives(count)` may answer in the server's place.
function account({ full = false } = {}) {
  const account = { seq: 0, items: new Map(), chunks: new Set(), answers: [], removed: [], sent: 0, chunkArrives: () => undefined }
  const answer = (status, body, as = status) => {
    account.answers.push(as)
    return new Response(body === undefined ? null : JSON.stringify(body), { status })
  }
  account.fetch = async (url, { method = 'GET', body } = {}) => {
    const path = new URL(url).pathname
    if (path.endsWith('/revisions')) return new Response(JSON.stringify({ revisions: [], before: 0, more: false }))
    if (path.startsWith('/v1/objects/')) {
      const instead = await account.chunkArrives(++account.sent)
      if (instead) return instead
      account.chunks.add(path.split('/').at(-1))
      return new Response(null, { status: 204 })
    }
    if (path.endsWith('/objects/remove')) {
      const { seen, digests } = JSON.parse(body)
      if (seen !== account.seq) return answer(409, { error: 'the account has changed since this device last synced' })
      account.removed.push(digests)
      for (const digest of digests) account.chunks.delete(digest)
      return answer(204)
    }
    assert.equal(`${method} ${path}`, 'POST /v1/sync')
    const { since, changes } = JSON.parse(body)
    if (full && changes.length && account.chunks.size) return answer(507, { error: 'the server has no more room for this account' })
    const news = [...account.items.values()].filter((item) => item.rev > since)
    const accepted = []
    const conflicts = []
    for (const change of changes) {
      const current = account.items.get(change.id)
      if ((current?.rev ?? 0) === change.base_rev) {
        account.items.set(change.id, { id: change.id, rev: ++account.seq, deleted: change.deleted, blob: change.blob })
        accepted.push({ id: change.id, rev: account.seq })
      } else {
        conflicts.push(current ?? { id: change.id, rev: 0, deleted: true, blob: '' })
      }
    }
    const items = news.filter((item) => !accepted.some((taken) => taken.id === item.id))
    return answer(200, { accepted, conflicts, items, cursor: account.seq, epoch: 'one' }, changes.length ? 200 : 'fetched')
  }
  return account
}

// What a browser keeps for the app, and a tab of it: the real sync loop
// over the real core, with the files on top as the files app has them.
// `alone` is kept when the tab that had the account before has stored all
// it had (storage.js).
function browser(t) {
  const disk = new Map()
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null, setItem() {}, removeItem() {} } })
  const tabs = []
  t.after(() => {
    for (const model of tabs) {
      model.stopped = true
      clearTimeout(model.timer)
    }
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else delete globalThis.localStorage
  })
  const tab = (alone = Promise.resolve()) => {
    const records = {
      alone,
      async apply(ops) {
        for (const { key, value } of ops) value === null ? disk.delete(key) : disk.set(key, value)
      },
      read: async (prefix) => [...disk].filter(([key]) => key.startsWith(prefix)),
    }
    const model = new Synced({ session, stored: [...disk], app: 'myfiles', records })
    tabs.push(model)
    const library = new Files(model)
    library.tidy()
    return { model, library }
  }
  return { disk, tab }
}

// Another device of the account syncs a folder of its own.
async function elsewhere() {
  const [link, replica] = [new Session(JSON.stringify(session)), new Replica(session.masterKey, '[]')]
  const id = replica.save_file('', JSON.stringify({ name: 'From the phone', folder: true, parent: '' }), 1)
  JSON.parse(link.finish_sync(replica, await send(link.sync_request(replica))))
  return id
}

// The upload that stopped: the server took a chunk of it, and with the
// second the connection was gone, so that it could not be asked to remove
// the first either. What waits is a folder. With `behind`, another device
// has synced since this browser last did. Then the server can be reached
// again. Gives what it answered from then on.
async function stuckThenBack(t, { behind }) {
  const server = account({ full: true })
  let reachable = true
  globalThis.fetch = (...request) => (reachable ? server.fetch(...request) : Promise.reject(TypeError('unreachable')))
  const { model, library } = browser(t).tab()
  await model.syncNow()
  const theirs = behind ? await elsewhere() : null
  server.chunkArrives = (count) => {
    if (count > 1) reachable = false
    return count > 1 ? Promise.reject(TypeError('unreachable')) : undefined
  }
  await assert.rejects(library.upload(source(2, 1), '', null, () => {}), /unreachable|fetch/i)
  await until(() => !library.removing, 'what was asked at once got no answer')
  assert.deepEqual([JSON.parse(model.replica.file_removals()).length, server.chunks.size], [1, 1])
  const mine = model.replica.save_file('', JSON.stringify({ name: 'Waiting', folder: true, parent: '' }), 2)
  reachable = true
  server.chunkArrives = () => undefined
  server.answers.length = 0
  await model.syncNow()
  // What follows by itself has followed when what waited is sent; where
  // it never is, that shows in what the server answered.
  for (let waited = 0; waited < 10000 && (model.syncing || model.replica.unsent() > 0); waited += 20) await pause(20)
  await pause(200)
  return { server, model, library, mine, theirs }
}

test('what an upload left is removed when the account is full of it, and what waited is sent', async (t) => {
  const { server, model, mine } = await stuckThenBack(t, { behind: false })
  assert.deepEqual(server.answers, [507, 204, 200])
  assert.deepEqual([model.replica.unsent(), server.chunks.size, server.items.has(mine)], [0, 0, true])
  assert.deepEqual(JSON.parse(model.replica.file_removals()), [])
})

test('a browser that is behind another device fetches first, and then makes room for what waits', async (t) => {
  const { server, model, library, mine, theirs } = await stuckThenBack(t, { behind: true })
  // Refused for what it carries; nothing removed for a device that is
  // behind; so what is new is fetched without sending, and then both work.
  assert.deepEqual(server.answers, [507, 409, 'fetched', 204, 200])
  assert.deepEqual([model.replica.unsent(), server.chunks.size, server.items.has(mine)], [0, 0, true])
  assert.deepEqual(JSON.parse(model.replica.file_removals()), [])
  assert.ok(library.list().some((each) => each.id === theirs))
})

test('a tab that takes over in the middle of an upload removes nothing of a file the other tab has made', async (t) => {
  const server = account()
  globalThis.fetch = server.fetch
  const { disk, tab } = browser(t)
  const listed = () => [...disk.keys()].filter((key) => key.startsWith('removal:')).length
  const first = tab()
  await first.model.syncNow()

  // The first tab is sending a file: its second chunk is on its way.
  let arrive
  server.chunkArrives = (count) => (count === 2 ? new Promise((resolve) => { arrive = resolve }) : undefined)
  const one = first.library.upload(source(2, 1), '', null, () => {})
  await until(() => arrive, 'the second chunk is on its way')
  assert.equal(listed(), 1)

  // A second tab opens and reads what is stored: an upload, of one chunk
  // so far. It has not taken the account yet, and the first tab goes on:
  // it makes the file, which the server has not got yet, and starts on
  // another, whose third chunk gets no answer.
  let closed
  const second = tab(new Promise((resolve) => { closed = resolve }))
  assert.equal(JSON.parse(second.model.replica.file_removals()).length, 1)
  server.chunkArrives = (count) => (count === 5 ? new Promise(() => {}) : undefined)
  arrive()
  const made = await one
  first.library.upload(source(3, 2), '', null, () => {}).catch(() => {})
  await until(() => server.sent === 5, 'the other file is on its way')
  assert.deepEqual([server.chunks.size, listed(), server.items.size], [4, 1, 0])

  // The second tab takes the account. It syncs, and by what it read the
  // first upload stopped with nothing to show for it. It asks for nothing
  // of an upload to be removed before the first tab has stored all it had.
  first.model.stopped = true
  await second.model.syncNow()
  await pause(100)
  assert.deepEqual([server.removed, server.chunks.size], [[], 4])

  // The first tab has closed what it kept. Now the second knows of the
  // file, as far as its chunks go, and of the upload that did stop: what
  // that one sent is removed, with the chunk it wrote down and never got
  // to the server, and the file keeps its two.
  await first.model.writes
  closed()
  await until(() => server.removed.length === 1 && !second.library.removing, 'what the stopped upload sent is removed')
  assert.deepEqual([server.removed[0].length, server.chunks.size], [3, 2])
  await second.model.writes
  assert.deepEqual([listed(), JSON.parse(second.model.replica.file_removals())], [0, []])

  // The page is loaded again: the file is there, goes to the server, and
  // every chunk it names is still on it.
  second.model.stopped = true
  const third = tab()
  await third.model.syncNow()
  await until(() => third.model.replica.unsent() === 0 && !third.model.syncing, 'the file is sent')
  const file = third.library.list().find((each) => each.id === made)
  assert.ok(server.items.has(made))
  assert.deepEqual(third.library.manifest(file.data).chunks.map((digest) => server.chunks.has(digest)), [true, true])
  assert.deepEqual(server.removed.length, 1)
})
