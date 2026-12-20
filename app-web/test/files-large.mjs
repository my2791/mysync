// Run after scripts/build-web.sh. Real WASM crypto, disposable local object store.
import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import init, { FileUpload, Replica } from '../src/core/mysync_core.js'
import { Files } from '../src/files/files.js'
import { hierarchy } from '../src/files/tree.js'
import { Synced } from '../src/sync.js'

await init({ module_or_path: readFileSync(new URL('../src/core/mysync_core_bg.wasm', import.meta.url)) })
globalThis.location = new URL('https://example.invalid/files/')
const replica = new Replica(Buffer.alloc(32, 1).toString('base64url'), '[]')
const files = new Files({ replica, changed() {}, persist: async () => true, session: { server: '' } })
const dir = mkdtempSync(join(tmpdir(), 'files-large-'))
const chunk = 4 * 1024 ** 2
try {
  // Exercise 64-bit sizes across the JS/WASM boundary without allocating 256 GiB.
  const large = new FileUpload(256n * 1024n ** 3n, '')
  const data = JSON.parse(large.manifest())
  large.free()
  assert.equal(data.size, 256 * 1024 ** 3)
  assert.throws(() => new FileUpload(BigInt(data.size) + 1n, ''))
  // Simulate 12,800 synced 16 MiB files (200 GiB) using digest placeholders.
  data.size = 4 * chunk
  data.chunks = Array(4).fill('a'.repeat(64))
  for (let i = 0; i < 12800; i++)
    replica.save_file('', JSON.stringify({ name: 'video' + i, folder: false, parent: '', data }), i)
  const items = files.list()
  assert.equal(items.reduce((sum, x) => sum + x.data.size, 0), 200 * 1024 ** 3)
  assert.ok(items.every(x => !x.data.chunks))
  assert.equal(hierarchy(items).visible(new Set()).at(-1).item.name, 'video12799')

  // Transfer a real file beyond the former ceiling, including a short tail.
  let attempts = 0
  globalThis.fetch = async (url, { body }) => {
    const path = join(dir, url.split('/').at(-1))
    if (++attempts === 1) return new Response(null, { status: 503 })
    if (!body) return new Response(readFileSync(path))
    writeFileSync(path, body)
    return new Response(null, { status: 204 })
  }
  const size = 32 * chunk + 17
  const id = await files.upload({
    size, name: 'large.bin', type: '',
    slice: (start, end) => new Blob([Buffer.alloc(Math.min(end, size) - start, start / chunk)]),
  }, '', null, () => {})
  const item = files.list().find(item => item.id === id)
  files.save(item, { favorite: true })
  const saved = files.list().find(item => item.id === id)
  assert.equal(saved.favorite, true)
  let written = 0, closed = false, aborted = false
  const sink = {
    async write(bytes) {
      assert.ok(bytes.length <= chunk)
      assert.ok(Buffer.from(bytes).equals(Buffer.alloc(bytes.length, written / chunk)))
      written += bytes.length
    },
    async close() { closed = true },
    async abort() { aborted = true },
  }
  await files.downloadTo(saved.data, sink, count => assert.equal(count, written))
  assert.equal(written, size)
  assert.ok(closed && !aborted)
  closed = false
  writeFileSync(join(dir, files.manifest(saved.data).chunks[0]), 'corrupt')
  await assert.rejects(files.downloadTo(saved.data, sink, () => {}))
  assert.ok(aborted && !closed)

  // An upload that stops half way leaves nothing on the server. This is the
  // app's own model over what a browser would keep, and a server that
  // stores chunks, has no versions of anything and removes what it is asked to.
  for (const name of readdirSync(dir)) rmSync(join(dir, name))
  const disk = new Map()
  const records = { async apply(ops) { for (const { key, value } of ops) value === null ? disk.delete(key) : disk.set(key, value) } }
  const session = { server: 'https://example.invalid', username: 'me', token: 't', masterKey: Buffer.alloc(32, 2).toString('base64url') }
  const open = () => {
    const model = new Synced({ session, records, stored: [...disk], app: 'myfiles' })
    model.syncSoon = () => {}
    return { model, library: new Files(model) }
  }
  const kept = () => readdirSync(dir).sort()
  const listed = () => [...disk.keys()].filter(key => key.startsWith('removal:'))
  let posted = 0, answer = () => undefined, asked = []
  globalThis.fetch = async (url, { method, body }) => {
    const parts = new URL(url).pathname.split('/')
    if (parts.at(-1) === 'revisions') return Response.json({ revisions: [], more: false, before: 0 })
    if (parts.at(-1) === 'remove') {
      asked.push(JSON.parse(body).digests)
      for (const digest of asked.at(-1)) rmSync(join(dir, digest), { force: true })
      return new Response(null, { status: 204 })
    }
    if (method === 'GET') return new Response(readFileSync(join(dir, parts.at(-1))))
    const instead = answer(++posted)
    if (instead) return instead
    // Whatever is sent has been written down, and stored, before.
    assert.ok(listed().length > 0)
    writeFileSync(join(dir, parts.at(-1)), body)
    return new Response(null, { status: 204 })
  }
  const source = (count, fill) => ({
    size: count * chunk, name: 'part.bin', type: '',
    slice: (start, end) => new Blob([Buffer.alloc(Math.min(end, count * chunk) - start, fill)]),
  })
  const until = async (done, what) => {
    for (let i = 0; !done() && i < 200; i++) await new Promise(resolve => setTimeout(resolve, 10))
    assert.ok(done(), what)
  }

  // One that goes through: nothing is left listed, and nothing is asked to go.
  let { model, library } = open()
  await library.upload(source(2, 1), '', null, () => {})
  await model.writes
  assert.deepEqual([kept().length, listed(), asked, JSON.parse(model.replica.file_removals())], [2, [], [], []])
  const whole = kept()

  // The server is full at the third chunk: the two it took are removed again.
  posted = 0
  answer = count => (count === 3 ? new Response(null, { status: 507 }) : undefined)
  await assert.rejects(library.upload(source(4, 2), '', null, () => {}), /HTTP 507/)
  await until(() => asked.length === 1 && !library.removing, 'the server is asked at once')
  await model.writes
  assert.deepEqual([asked[0].length, kept(), listed(), JSON.parse(model.replica.file_removals())], [3, whole, [], []])

  // Nothing is sent while this browser cannot store what it sends.
  posted = 0
  asked = []
  answer = () => undefined
  const apply = records.apply
  records.apply = () => Promise.reject(Error('no room'))
  await assert.rejects(library.upload(source(2, 4), '', null, () => {}), /no room\)\. A file is not sent while that is so\.$/)
  records.apply = apply
  // What was written down and never sent is asked about all the same, and then forgotten.
  await until(() => asked.length === 1 && !library.removing, 'the server is asked at once')
  await model.persist()
  assert.deepEqual([posted, kept(), listed()], [0, whole, []])
  asked = []

  // The page is closed on an upload: its second chunk gets no answer. What
  // it sent is on the server, and written down in what the browser keeps.
  answer = count => (count === 2 ? new Promise(() => {}) : undefined)
  library.upload(source(3, 5), '', null, () => {})
  await until(() => posted === 2, 'the second chunk is on its way')
  assert.deepEqual([kept().length, listed().length], [3, 1])
  // While it is under way nothing of it is removed.
  await library.removeDeleted()
  assert.deepEqual([kept().length, asked], [3, []])
  model.stopped = true
  // The page is opened again, and asks after its first sync.
  ;({ model, library } = open())
  assert.equal(JSON.parse(model.replica.file_removals()).length, 1)
  await library.removeDeleted()
  await model.writes
  assert.deepEqual([asked.length, kept(), listed()], [1, whole, []])
  model.replica.free()
  console.log('Large library, streaming, retry, integrity and stopped upload checks passed')
} finally {
  replica.free()
  rmSync(dir, { recursive: true, force: true })
}
