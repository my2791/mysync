// The pictures of the notes (src/notes/images.js), with the real core and a
// server that is a function. Run after scripts/build-web.sh.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import init, { FileUpload, Replica } from '../src/core/mysync_core.js'
import { noteImages } from '../src/notes/images.js'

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
