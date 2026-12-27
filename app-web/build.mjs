// Bundles the web apps into dist/, one site ready for any static host. Each
// app's source is in its own folder of src/ and lands in the folder of the same
// name: the notes in notes/, the password vault in vault/, the tasks in tasks/, the contacts in contacts/, the books in books/, the recipes in recipes/, the repositories in repos/ and the
// account page in account/; the address alone leads to the account page. The Rust core must have
// been compiled to src/core first (scripts/build-web.sh does both).
//
// MYSYNC_SERVER, if set, is the server address the sign-in screens start with.
//
// Scripts, styles and the WebAssembly file get a fingerprint in their name,
// so a browser never mixes files from two versions; only the pages keep
// their names.
//
// Each app's sw.js gets the list of all of its files, so that the browser
// keeps a copy and the app opens with no connection.
import { build } from 'esbuild'
import { createHash } from 'node:crypto'
import { cp, mkdir, readFile, rm, writeFile } from 'node:fs/promises'

const out = 'dist'
const fingerprint = (bytes) => createHash('sha256').update(bytes).digest('hex').slice(0, 12)
const wasm = await readFile('src/core/mysync_core_bg.wasm')
// One copy for the whole site, beside the apps' folders.
const wasmFile = `../core-${fingerprint(wasm)}.wasm`
const plain = ['icon.svg', 'icon-192.png', 'icon-512.png', 'apple-touch-icon.png', 'manifest.webmanifest']

/**
 * Compiles the page, script and styles in `src` into the site's folder
 * `name`. Returns the names the script and the styles got.
 */
async function page(src, name) {
  const folder = `${out}/${name}`
  await mkdir(folder, { recursive: true })
  const pdf = {}
  if (name === 'files') {
    for (const [key, base] of [['PDF_MODULE', 'pdf'], ['PDF_WORKER', 'pdf.worker']]) {
      const bytes = await readFile('node_modules/pdfjs-dist/legacy/build/' + base + '.min.mjs')
      const file = base + '-' + fingerprint(bytes) + '.js'
      await writeFile(folder + '/' + file, bytes)
      pdf[key] = './' + file
    }
    await cp('node_modules/pdfjs-dist/LICENSE', folder + '/pdfjs-LICENSE.txt')
  }
  const result = await build({
    entryPoints: [`${src}/main.js`, `${src}/style.css`],
    bundle: true,
    format: 'esm',
    minify: true,
    target: ['es2022'],
    outdir: folder,
    entryNames: '[name]-[hash]',
    metafile: true,
    define: {
      ...Object.fromEntries(Object.entries(pdf).map(([key, url]) => [key, JSON.stringify(url)])),
      WASM_FILE: JSON.stringify(wasmFile),
      DEFAULT_SERVER: JSON.stringify((process.env.MYSYNC_SERVER || '').replace(/\/+$/, '')),
    },
    logLevel: 'info',
  })
  const built = (entry) =>
    Object.entries(result.metafile.outputs)
      .find(([, output]) => output.entryPoint === entry)[0]
      .slice(folder.length + 1)
  const script = built(`${src}/main.js`)
  const styles = built(`${src}/style.css`)
  const html = (await readFile(`${src}/index.html`, 'utf8'))
    .replace('href="style.css"', `href="${styles}"`)
    .replace('src="app.js"', `src="${script}"`)
  await writeFile(`${folder}/index.html`, html)
  return { folder, script, styles, extra: Object.values(pdf) }
}

/** An app: a page with icons, that installs and opens with no connection. */
async function app(src, name) {
  const { folder, script, styles, extra } = await page(src, name)
  // What the running app compares itself with, to notice that a newer one is out.
  await writeFile(`${folder}/version.json`, JSON.stringify({ build: `${script} ${styles}` }))
  for (const file of plain) await cp(`${src}/${file}`, `${folder}/${file}`)

  // The page first: './' is how the service worker knows it.
  const files = ['./', script, styles, wasmFile, ...plain, ...extra]
  const all = createHash('sha256')
  for (const file of files) all.update(await readFile(`${folder}/${file === './' ? 'index.html' : file}`))
  const worker = (await readFile('src/sw.js', 'utf8'))
    .replace("'__APP__'", JSON.stringify(name))
    .replace("'__BUILD__'", JSON.stringify(all.digest('hex').slice(0, 12)))
    .replace("['__FILES__']", JSON.stringify(files))
  await writeFile(`${folder}/sw.js`, worker)
}

await rm(out, { recursive: true, force: true })
await mkdir(out, { recursive: true })
await writeFile(`${out}/${wasmFile.slice(3)}`, wasm)
await cp('src/site.html', `${out}/index.html`)
await app('src/notes', 'notes')
await app('src/vault', 'vault')
await app('src/tasks', 'tasks')
await app('src/contacts', 'contacts')
await app('src/books', 'books')
await app('src/recipes', 'recipes')
await app('src/repos', 'repos')
await app('src/files', 'files')
await app('src/finance', 'finance')
await page('src/account', 'account')
