// Run after scripts/build-web.sh. Real WASM crypto, disposable local object store.
import assert from 'node:assert/strict'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import init, { FileUpload, Replica } from '../src/core/mysync_core.js'
import { Files } from '../src/files/files.js'
import { hierarchy } from '../src/files/tree.js'

await init({ module_or_path: readFileSync(new URL('../src/core/mysync_core_bg.wasm', import.meta.url)) })
globalThis.location = new URL('https://example.invalid/files/')
const replica = new Replica(Buffer.alloc(32, 1).toString('base64url'), '[]')
const files = new Files({ replica, changed() {}, session: { server: '' } })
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
  console.log('Large library, streaming, retry and integrity checks passed')
} finally {
  replica.free()
  rmSync(dir, { recursive: true, force: true })
}
