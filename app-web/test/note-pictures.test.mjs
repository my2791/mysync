// The pictures of the notes (src/notes/images.js), with the real core and a
// server that is a function. Run after scripts/build-web.sh.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import init, { FileUpload, Replica, Session } from '../src/core/mysync_core.js'
import { send } from '../src/api.js'
import { noteImages } from '../src/notes/images.js'
import { Synced } from '../src/sync.js'

await init({ module_or_path: readFileSync(new URL('../src/core/mysync_core_bg.wasm', import.meta.url)) })
globalThis.location = new URL('https://example.invalid/notes/')
const MiB = 1024 * 1024
const note = '11111111-1111-4111-8111-111111111111'

// The notes of a device, as far as the pictures ask: `stored` counts how
// often what the core wants stored was stored.
function device() {
  const replica = new Replica(Buffer.alloc(32, 1).toString('base64url'), '[]')
  const model = Object.assign(new EventTarget(), {
    replica, session: { server: 'https://example.invalid', token: 'token' }, stopped: false, storageProblem: '', stored: 0,
    changed() {},
    persist: async () => {
      model.stored++
      return true
    },
  })
  return { replica, model, images: noteImages(model, () => note) }
}

test('a picture that stops on its way leaves a record of what the server took', async () => {
  const { replica, model, images } = device()
  // The server takes the first chunk and has no room for the second.
  const sent = []
  globalThis.fetch = async (url, { body }) => {
    sent.push({ bytes: body.length, stored: model.stored })
    return new Response(null, { status: sent.length === 1 ? 204 : 507 })
  }
  await assert.rejects(images.add(new File([new Uint8Array(6 * MiB)], 'large.png', { type: 'image/png' })), /HTTP 507/)
  assert.equal(sent.length, 2)
  // Each chunk was written down, and that stored, before it was sent.
  assert.deepEqual(sent.map(({ stored }) => stored), [1, 2])
  assert.equal(JSON.parse(replica.files()).length, 0)
  // No file names the chunk the server took: the upload is listed, so that the server is asked to remove it.
  const left = JSON.parse(replica.file_removals())
  assert.equal(left.length, 1)
  // It stays listed when the app is opened again, having been stored.
  assert.ok(model.stored > 2)
})

test('a picture that arrives is a file attached to the note, with nothing left to remove', async () => {
  const { replica, images } = device()
  globalThis.fetch = async () => new Response(null, { status: 204 })
  const { id, name } = await images.add(new File([new Uint8Array(5 * MiB)], 'photo.png', { type: 'image/png' }))
  assert.equal(name, 'photo.png')
  const [file] = JSON.parse(replica.files())
  assert.deepEqual([file.id, file.fields.name, file.fields.links, file.fields.data.size], [id, 'photo.png', [note], 5 * MiB])
  assert.deepEqual(JSON.parse(replica.file_removals()), [])
  assert.equal(images.about(id).name, 'photo.png')
})

test('a version larger than a note takes is not fetched to be shown', async () => {
  const { replica, images } = device()
  // A file of 33 MiB, as Files lets a picture be replaced by, without its bytes.
  const upload = new FileUpload(BigInt(33 * MiB), 'image/png')
  const data = JSON.parse(upload.manifest())
  upload.free()
  data.chunks = Array(9).fill('a'.repeat(64))
  const id = replica.save_file('', JSON.stringify({ name: 'huge.png', folder: false, parent: '', data, links: [note] }), 1)
  let fetched = 0
  globalThis.fetch = async () => {
    fetched++
    return new Response(null, { status: 404 })
  }
  assert.equal(images.about(id).name, 'huge.png')
  await assert.rejects(images.load(id), /larger than 32 MiB/)
  assert.equal(fetched, 0)
})

// An account on a server with the real one's rules for a sync and for a
// removal (store.rs: `sync`, `queue_removals`), as far as these tests go.
// It has room for what a sync carries only while no chunk is kept.
function account() {
  const account = { seq: 0, items: new Map(), chunks: 0, reachable: true, answers: [] }
  const answer = (status, body, as = status) => {
    account.answers.push(as)
    return new Response(body === undefined ? null : JSON.stringify(body), { status })
  }
  account.fetch = async (url, { method = 'GET', body } = {}) => {
    const path = new URL(url).pathname
    // The first chunk of an upload is taken, and with the second the connection is gone.
    if (path.startsWith('/v1/objects/') && account.chunks) account.reachable = false
    if (!account.reachable) throw TypeError('unreachable')
    if (path.endsWith('/revisions')) return new Response(JSON.stringify({ revisions: [], before: 0, more: false }))
    if (path.startsWith('/v1/objects/')) {
      account.chunks++
      return new Response(null, { status: 204 })
    }
    if (path.endsWith('/objects/remove')) {
      if (JSON.parse(body).seen !== account.seq) return answer(409, { error: 'the account has changed since this device last synced' })
      account.chunks = 0
      return answer(204)
    }
    assert.equal(`${method} ${path}`, 'POST /v1/sync')
    const { since, changes } = JSON.parse(body)
    if (changes.length && account.chunks) return answer(507, { error: 'the server has no more room for this account' })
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

// A browser signed in to that account: the real sync loop over the real
// core, and the notes' pictures on top of it.
function browser(t) {
  const session = { server: 'https://example.invalid', username: 'ann', token: 'token', masterKey: Buffer.alloc(32, 1).toString('base64url') }
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: { getItem: () => null, setItem() {}, removeItem() {} } })
  const model = new Synced({ session, stored: [], app: 'mysync', records: { apply: async () => {} } })
  t.after(() => {
    model.stopped = true
    clearTimeout(model.timer)
    if (previous) Object.defineProperty(globalThis, 'localStorage', previous)
    else delete globalThis.localStorage
  })
  return { session, model, images: noteImages(model, () => note) }
}

// Another device of the account syncs a note of its own.
async function elsewhere(session) {
  const [link, replica] = [new Session(JSON.stringify(session)), new Replica(session.masterKey, '[]')]
  const id = replica.create_note('From the phone', '', '[]', 1)
  JSON.parse(link.finish_sync(replica, await send(link.sync_request(replica))))
  return id
}

// The picture that stopped: the server took a chunk of it, and could not
// be asked to remove it again before the connection was gone. What waits
// is a note. With `behind`, another device has synced since this browser
// last did. Then the server can be reached again. Gives what it answered
// from then on.
async function stuckThenBack(t, { behind }) {
  const server = account()
  globalThis.fetch = server.fetch
  const { session, model, images } = browser(t)
  await model.syncNow()
  const theirs = behind ? await elsewhere(session) : null
  await assert.rejects(images.add(new File([new Uint8Array(6 * MiB)], 'large.png', { type: 'image/png' })), /unreachable|fetch|storage/i)
  // What was asked at once got no answer either.
  await new Promise((resolve) => setTimeout(resolve, 20))
  assert.deepEqual([JSON.parse(model.replica.file_removals()).length, server.chunks, server.reachable], [1, 1, false])
  const mine = model.replica.create_note('Waiting', '', '[]', 2)
  server.reachable = true
  server.answers.length = 0
  await model.syncNow()
  // What follows by itself has followed when what waited is sent; where
  // it never is, that shows in what the server answered. Nothing is asked
  // after that.
  const pause = (time) => new Promise((resolve) => setTimeout(resolve, time))
  for (let waited = 0; waited < 10000 && (model.syncing || model.replica.unsent() > 0); waited += 20) await pause(20)
  await pause(200)
  return { server, model, mine, theirs }
}

test('what a picture left is removed when the account is full of it, and what waited is sent', async (t) => {
  const { server, model, mine } = await stuckThenBack(t, { behind: false })
  assert.deepEqual(server.answers, [507, 204, 200])
  assert.deepEqual([model.replica.unsent(), server.chunks, server.items.has(mine)], [0, 0, true])
  assert.deepEqual(JSON.parse(model.replica.file_removals()), [])
})

test('a browser that is behind another device fetches first, and then makes room for what waits', async (t) => {
  const { server, model, mine, theirs } = await stuckThenBack(t, { behind: true })
  // Refused for what it carries; nothing removed for a device that is
  // behind; so what is new is fetched without sending, and then both work.
  assert.deepEqual(server.answers, [507, 409, 'fetched', 204, 200])
  assert.deepEqual([model.replica.unsent(), server.chunks, server.items.has(mine)], [0, 0, true])
  assert.deepEqual(JSON.parse(model.replica.file_removals()), [])
  assert.ok(JSON.parse(model.replica.notes()).some((each) => each.id === theirs))
})
