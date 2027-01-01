// End-to-end test of the books: the notes app and the books as two
// folders of one site, and a real server on an origin of its own, as in
// production.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/books-e2e.mjs
//
// Open Library is played by the test: nothing here leaves the machine.
// Set SHOTS to a folder to keep screenshots.
import { spawn } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { extname, join, normalize } from 'node:path'
import assert from 'node:assert/strict'
import { chromium } from 'playwright'

const root = new URL('../..', import.meta.url).pathname
const port = 19000 + Math.floor(Math.random() * 900)
const api = `http://127.0.0.1:${port}`
const site = `http://localhost:${port + 1000}`
const notesOrigin = `${site}/notes/`
const booksOrigin = `${site}/books/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-books-e2e-'))
const shots = process.env.SHOTS
const binary = process.env.MYSYNC_BIN || join(root, 'target/debug/mysync')

const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm', '.svg': 'image/svg+xml', '.png': 'image/png', '.webmanifest': 'application/manifest+json' }
// Set to cut the web apps' hosts off, as when there is no connection.
let webDown = false
const serve = (folder, origin) =>
  createServer((request, response) => {
    if (webDown) return request.socket.destroy()
    const path = normalize(new URL(request.url, origin).pathname).replace(/\/$/, '/index.html')
    try {
      const body = readFileSync(join(root, 'app-web', folder, path))
      response.writeHead(200, { 'content-type': types[extname(path)] || 'application/octet-stream' }).end(body)
    } catch {
      response.writeHead(404).end()
    }
  }).listen(Number(new URL(origin).port), '127.0.0.1')
const webs = [serve('dist', site)]

const server = spawn(binary, [], {
  // The photos of a book are kept where the server keeps files.
  env: { ...process.env, MYSYNC_LISTEN: `127.0.0.1:${port}`, MYSYNC_DATA: join(dir, 'db.sqlite'), MYSYNC_OBJECTS: join(dir, 'objects'), MYSYNC_ORIGINS: site, MYSYNC_REGISTRATION: 'first' },
  stdio: ['ignore', 'inherit', 'inherit'],
})
for (let i = 0; ; i++) {
  try {
    if ((await fetch(`${api}/v1/health`)).ok) break
  } catch {}
  if (i > 100) throw new Error('the server did not start')
  await new Promise((r) => setTimeout(r, 100))
}

const browser = await chromium.launch()
// What Open Library was asked, and what it answers.
const asked = []
let libraryDown = false
const picture = readFileSync(join(root, 'app-web/src/books/icon-192.png'))
const pride = '9780141439518'
const byIsbn = {
  [`ISBN:${pride}`]: {
    [`ISBN:${pride}`]: {
      title: 'Pride and Prejudice',
      authors: [{ name: 'Jane Austen' }],
      publishers: [{ name: 'Penguin Classics' }],
      publish_date: 'December 31, 2002',
      number_of_pages: 480,
      cover: { large: 'https://covers.openlibrary.org/b/id/8739161-L.jpg' },
      // What it is filed under, in the disorder Open Library has it in.
      subjects: [{ name: 'Courtship -- Fiction' }, { name: 'Love stories' }, { name: 'Romance' }, { name: 'Classic Literature' }, { name: 'England -- Fiction' }, { name: 'Sisters' }, { name: 'Roman anglais' }, { name: 'Romance fiction' }],
    },
  },
}
const byWords = {
  // What an ISBN is also asked of: the search, which knows the language of that edition.
  [`isbn:${pride}`]: [
    { title: 'Pride and Prejudice', author_name: ['Jane Austen'], language: ['fre', 'eng', 'ita'], subject: ['Science fiction'], editions: { docs: [{ title: 'Pride and Prejudice', language: ['eng'], isbn: [pride] }] } },
  ],
  'middlemarch eliot': [
    { title: 'Middlemarch', author_name: ['George Eliot'], first_publish_year: 1871, number_of_pages_median: 880, language: ['eng', 'ger'], subject: ['English fiction', 'Historical fiction', 'Classic Literature', 'Married women', 'Fiction, historical', 'City and town life'], editions: { docs: [{ title: 'Middlemarch', isbn: ['0141439548', '9780141439549'], publisher: ['Penguin'], language: ['eng'] }] } },
    { title: 'Middlemarch in the Twenty-First Century', author_name: ['Karen Chase'], first_publish_year: 2006 },
  ],
}
// What the core makes of those subjects: the three genres they name most.
const GENRES_OF_PRIDE = ['Romance', 'Classics', 'Fiction']
const GENRES_OF_MIDDLEMARCH = ['Historical fiction', 'Classics', 'Fiction']
const password = 'correct horse battery'
const eventually = async (check, what) => {
  let last
  for (let i = 0; i < 100; i++) {
    try {
      return await check()
    } catch (error) {
      last = error
      await new Promise((r) => setTimeout(r, 100))
    }
  }
  throw new Error(`${what}: ${last?.message}`)
}

async function device(name, origin) {
  const context = await browser.newContext({ viewport: { width: 1100, height: 700 } })
  // Open Library, as far as the books ask it.
  await context.route('https://openlibrary.org/**', (route) => {
    const request = route.request()
    asked.push({ url: request.url(), headers: request.headers() })
    const url = new URL(request.url())
    const body = libraryDown ? null : url.pathname === '/api/books' ? byIsbn[url.searchParams.get('bibkeys')] || {} : url.pathname === '/search.json' ? { docs: byWords[url.searchParams.get('q') || url.searchParams.get('title')] || [] } : null
    if (!body) return route.fulfill({ status: 503, headers: { 'access-control-allow-origin': '*' }, body: 'down' })
    return route.fulfill({ status: 200, contentType: 'application/json', headers: { 'access-control-allow-origin': '*' }, body: JSON.stringify(body) })
  })
  await context.route('https://covers.openlibrary.org/**', (route) => {
    asked.push({ url: route.request().url(), headers: route.request().headers() })
    return route.fulfill({ status: 200, contentType: 'image/png', headers: { 'access-control-allow-origin': '*' }, body: picture })
  })
  const page = await context.newPage()
  page.on('pageerror', (error) => { throw new Error(`${name}: ${error.message}`) })
  page.on('console', (m) => m.type() === 'error' && !/Failed to load resource|ERR_INTERNET_DISCONNECTED/.test(m.text()) && console.error(`${name} console:`, m.text()))
  page.on('dialog', (dialog) => dialog.accept())
  await page.goto(origin)
  return { context, page }
}
const signIn = async (page) => {
  await page.getByLabel('Server').fill(api)
  await page.getByLabel('Username').fill('davide')
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await page.locator('.sidebar').waitFor()
}
// Waits until the server has everything this device changed.
const saved = async (page, app = 'mybooks', store = 'books') => {
  await page.evaluate(async ([app, store]) => {
    const records = window[app][store]
    for (let i = 0; i < 100 && (records.unsent || records.syncing); i++) {
      await records.syncNow()
      await new Promise((r) => setTimeout(r, 50))
    }
    if (records.unsent) throw new Error('changes were not sent')
  }, [app, store])
}
const sync = (page) => page.evaluate(() => window.mybooks.books.syncNow())
const model = (page, call, ...args) => page.evaluate(([call, args]) => window.mybooks.books[call](...args), [call, args])
const titles = (page) => page.locator('.books .title').allInnerTexts()
const view = (page, name) => page.locator('.views button', { has: page.locator('.name', { hasText: new RegExp(`^${name}$`) }) }).click()
// What the sidebar says is where: `{ Reading: '1', 'To read': '' }`.
const counts = (page) =>
  page.locator('.views li:not(.label) button').evaluateAll((buttons) =>
    Object.fromEntries(buttons.map((button) => [button.querySelector('.name').textContent, button.querySelector('.count').textContent])))
const field = (page, name) => page.locator(`dialog.bookform [name=${name}]`)
const lookUp = async (page, typed) => {
  await page.getByLabel('ISBN, or title and author').fill(typed)
  await page.getByRole('button', { name: 'Look up' }).click()
}
// Where the open book stands, without the mark of what is not yet sent.
const standing = async (page) => (await page.locator('.book .standing').innerText()).replace(/^● /, '')
const shot = async (page, name) => shots && page.screenshot({ path: join(shots, `books-${name}.png`) })
// What the server keeps of the photos: the sealed chunks, as files.
const chunks = () => (existsSync(join(dir, 'objects')) ? readdirSync(join(dir, 'objects'), { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()).map((entry) => readFileSync(join(entry.parentPath, entry.name))) : [])
// The bytes of a photo as a device opens it, and how wide the picture the viewer shows is.
const opened = (page, id) => page.evaluate(async (id) => [...new Uint8Array(await (await window.mybooks.books.photo(id)).picture.arrayBuffer())], id)
const shownWidth = (page) => page.locator('dialog.photo img:not(.small)').evaluate((img) => img.decode().then(() => img.naturalWidth))

try {
  // The account is made in the notes app, which also writes a note.
  const notes = await device('notes', notesOrigin)
  await notes.page.getByLabel('Server').fill(api)
  await notes.page.getByLabel('Server').blur()
  await notes.page.getByRole('button', { name: 'Create an account' }).click()
  await notes.page.getByLabel('Username').fill('davide')
  await notes.page.getByLabel('Password', { exact: true }).fill(password)
  await notes.page.getByLabel('Repeat password').fill(password)
  await notes.page.getByRole('button', { name: 'Create account' }).click()
  await notes.page.getByRole('button', { name: 'New note' }).first().click()
  await notes.page.locator('.cm-content').click()
  await notes.page.keyboard.type('a note, not a book')
  await saved(notes.page, 'mysync', 'notes')
  // The menu leads from the notes to the books.
  assert.equal(await notes.page.locator('nav.apps a', { hasText: 'Books' }).getAttribute('href'), '../books/')

  // The same account opens the books: no book, and the note is none.
  const a = await device('a', booksOrigin)
  assert.equal(await a.page.title(), 'mybooks')
  await signIn(a.page)
  assert.equal(await a.page.locator('nav.apps a[aria-current]').innerText(), 'Books')
  await a.page.locator('.books .none', { hasText: 'Nothing is being read' }).waitFor()
  assert.deepEqual(await counts(a.page), { Reading: '', 'To read': '', Read: '', 'All books': '', Quotes: '', Photos: '', Search: '' })

  // A book is looked up by its ISBN. Open Library hears the number and
  // nothing of the account: no session, no cookie, not where it came from.
  await a.page.getByRole('button', { name: 'Add a book' }).click()
  await lookUp(a.page, '978-0-14-143951-9')
  await a.page.locator('dialog.lookup .message', { hasText: 'is no ISBN' }).waitFor()
  assert.equal(asked.length, 0)
  await lookUp(a.page, '978-0-14-143951-8')
  // What it found says which language the book is in.
  assert.match(await a.page.locator('.found button', { hasText: 'Pride and Prejudice' }).innerText(), /Jane Austen · 2002 · Penguin Classics · English/)
  // And what it is: the three genres its subjects name most.
  assert.equal(await a.page.locator('.found .genres').innerText(), GENRES_OF_PRIDE.join(' · '))
  // The ISBN was asked of two places: the book, and the search, for its language.
  assert.deepEqual(asked.map((request) => request.url.replace(/&fields=.*/, '')).sort(), [
    `https://openlibrary.org/api/books?bibkeys=ISBN:${pride}&format=json&jscmd=data`,
    `https://openlibrary.org/search.json?q=isbn:${pride}&limit=1`,
  ])
  for (const request of asked) for (const header of ['authorization', 'cookie', 'referer']) assert.equal(request.headers[header], undefined, header)
  await a.page.locator('.found button', { hasText: 'Pride and Prejudice' }).click()
  assert.equal(await field(a.page, 'title').inputValue(), 'Pride and Prejudice')
  assert.equal(await field(a.page, 'authors').inputValue(), 'Jane Austen')
  assert.equal(await field(a.page, 'publisher').inputValue(), 'Penguin Classics')
  assert.equal(await field(a.page, 'year').inputValue(), '2002')
  assert.equal(await field(a.page, 'pages').inputValue(), '480')
  assert.equal(await field(a.page, 'isbn').inputValue(), pride)
  assert.equal(await field(a.page, 'language').inputValue(), 'English')
  assert.equal(await field(a.page, 'genres').inputValue(), GENRES_OF_PRIDE.join(', '))
  // Its cover is fetched, and made small in the browser.
  await a.page.locator('dialog.bookform .preview img.cover').waitFor()
  assert.equal(asked.at(-1).url, 'https://covers.openlibrary.org/b/id/8739161-L.jpg')
  assert.equal(asked.at(-1).headers.referer, undefined)
  await field(a.page, 'tags').fill('classics english')
  await shot(a.page, 'form')
  await a.page.getByRole('button', { name: 'Add the book' }).click()
  // The new book is open, with what was looked up.
  assert.equal(await a.page.locator('.book .info .title').innerText(), 'Pride and Prejudice')
  assert.equal(await standing(a.page), 'To read')
  assert.match(await a.page.locator('.book .facts').innerText(), /Penguin Classics · 2002 · 480 pages · English · ISBN 9780141439518/)
  assert.match(await a.page.locator('.book .info img.cover').getAttribute('src'), /^data:image\/jpeg;base64,/)
  const [book] = await model(a.page, 'books', '', '', '')
  assert.deepEqual([book.title, book.status, book.tags, book.pages, book.language, book.genres], ['Pride and Prejudice', 'want', ['classics', 'english'], 480, 'English', GENRES_OF_PRIDE])
  assert.deepEqual(await a.page.locator('.book .tags button.genre').allInnerTexts(), GENRES_OF_PRIDE)
  // The sidebar has its genres, by name, and its tags.
  assert.deepEqual(await counts(a.page), { Reading: '', 'To read': '1', Read: '', 'All books': '1', Quotes: '', Photos: '', Search: '', Classics: '1', Fiction: '1', Romance: '1', '#classics': '1', '#english': '1' })

  // Reading it: the day it began, the page it is at, and a passage out of it.
  await a.page.getByRole('button', { name: 'Start reading' }).click()
  assert.equal(await standing(a.page), 'Reading since today')
  assert.equal((await counts(a.page)).Reading, '1')
  await a.page.getByLabel('Page read to').fill('500')
  await a.page.getByRole('button', { name: 'Save page' }).click()
  await a.page.locator('.book > .message', { hasText: 'the book has 480 pages' }).waitFor()
  await a.page.getByLabel('Page read to').fill('120')
  await a.page.getByRole('button', { name: 'Save page' }).click()
  await eventually(async () => assert.equal((await model(a.page, 'book', book.id)).page, 120), 'the page is kept')
  await a.page.getByRole('button', { name: 'Add quote' }).click()
  await a.page.locator('form.quote .message', { hasText: 'a quote needs some words' }).waitFor()
  await a.page.getByLabel('Add a quote').fill('It is a truth universally acknowledged, that a single man in possession of a good fortune, must be in want of a wife.')
  await a.page.getByLabel('Page of the quote').fill('3')
  await a.page.getByRole('button', { name: 'Add quote' }).click()
  await a.page.locator('.book .quotes blockquote', { hasText: 'a truth universally acknowledged' }).waitFor()
  assert.match(await a.page.locator('.book .quotes .source').innerText(), /p\. 3$/)
  await a.page.getByRole('button', { name: '4 stars' }).click()
  assert.equal(await a.page.getByRole('button', { name: '4 stars' }).getAttribute('aria-pressed'), 'true')
  assert.equal(await a.page.getByRole('button', { name: '5 stars' }).getAttribute('aria-pressed'), 'false')
  await shot(a.page, 'book')
  // Back in the list, the book says where it stands.
  await a.page.locator('button.up').click()
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice'])
  assert.match(await a.page.locator('.books .meta').innerText(), /Page 120 of 480 \(25%\) · Started today · 1 quote/)
  assert.equal(await a.page.locator('.books .stars').getAttribute('aria-label'), '4 of 5 stars')

  // Another is found by some words of its title, and a book that is here
  // already is said to be.
  await view(a.page, 'To read')
  await a.page.getByRole('button', { name: 'Add a book' }).click()
  await lookUp(a.page, pride)
  await a.page.locator('.found .badge', { hasText: 'Already in your books' }).waitFor()
  await lookUp(a.page, 'middlemarch  eliot')
  await a.page.locator('.found button', { hasText: 'Middlemarch in the Twenty-First Century' }).waitFor()
  assert.equal(new URL(asked.at(-1).url).searchParams.get('q'), 'middlemarch eliot')
  await a.page.locator('.found button', { hasText: 'George Eliot' }).click()
  assert.deepEqual([await field(a.page, 'year').inputValue(), await field(a.page, 'pages').inputValue(), await field(a.page, 'isbn').inputValue()], ['1871', '880', '9780141439549'])
  // The language of the edition that was found, not every one the work was put into.
  assert.equal(await field(a.page, 'language').inputValue(), 'English')
  assert.equal(await field(a.page, 'genres').inputValue(), GENRES_OF_MIDDLEMARCH.join(', '))
  await field(a.page, 'language').fill('')
  await a.page.getByRole('button', { name: 'Add the book' }).click()
  await a.page.locator('.book .info .title', { hasText: 'Middlemarch' }).waitFor()
  assert.equal(await a.page.locator('.book .info .cover.none').innerText(), 'M')
  // Open Library out of reach: the book is typed in, onto the shelf it belongs on.
  await a.page.locator('button.up').click()
  libraryDown = true
  await a.page.getByRole('button', { name: 'Add a book' }).click()
  await lookUp(a.page, 'emma')
  await a.page.locator('dialog.lookup .message', { hasText: 'Open Library answered with an error (503).' }).waitFor()
  libraryDown = false
  await a.page.getByRole('button', { name: 'Type it in instead' }).click()
  await a.page.getByRole('button', { name: 'Add the book' }).click()
  await a.page.locator('dialog.bookform .message', { hasText: 'a book needs a title' }).waitFor()
  await field(a.page, 'title').fill('Emma')
  await field(a.page, 'authors').fill('Jane Austen')
  // The form offers the languages the other books are in, and takes any other.
  assert.deepEqual(await a.page.locator('dialog.bookform datalist option').evaluateAll((options) => options.map((option) => option.value)), ['English'])
  await field(a.page, 'language').fill('Italiano')
  // And the genres the other books are of, to be had with a click; any other can be typed.
  const choice = (name) => a.page.locator('dialog.bookform .choices button', { hasText: new RegExp(`^${name}$`) })
  assert.deepEqual(await a.page.locator('dialog.bookform .choices button').allInnerTexts(), ['Classics', 'Fiction', 'Historical fiction', 'Romance'])
  await choice('Romance').click()
  await choice('Classics').click()
  assert.deepEqual([await field(a.page, 'genres').inputValue(), await choice('Romance').getAttribute('aria-pressed')], ['Romance, Classics', 'true'])
  await choice('Classics').click()
  assert.equal(await field(a.page, 'genres').inputValue(), 'Romance')
  // More genres than a book may have are refused with the reason, not dropped unseen.
  await field(a.page, 'genres').fill('a, b, c, d, e, f, g, h, i, j, k')
  await a.page.getByRole('button', { name: 'Add the book' }).click()
  await a.page.locator('dialog.bookform .message', { hasText: 'a book has 10 genres at most, and here are 11' }).waitFor()
  // Commas part them, and nothing else does.
  await field(a.page, 'genres').fill('Romance, comedy of manners; of errors')
  assert.equal(await choice('Romance').getAttribute('aria-pressed'), 'true')
  await field(a.page, 'genres').fill('Romance, comedy of manners')
  await field(a.page, 'shelf').selectOption('read')
  await a.page.getByRole('button', { name: 'Add the book' }).click()
  await a.page.locator('.book .info .title', { hasText: 'Emma' }).waitFor()
  assert.equal(await standing(a.page), 'Read')
  await a.page.locator('button.up').click()
  assert.deepEqual(await counts(a.page), { Reading: '1', 'To read': '1', Read: '1', 'All books': '3', Quotes: '1', Photos: '', Search: '', Classics: '2', 'Comedy of manners': '1', Fiction: '2', 'Historical fiction': '1', Romance: '2', '#classics': '1', '#english': '1' })
  await view(a.page, 'All books')
  assert.deepEqual(await titles(a.page), ['Emma', 'Middlemarch', 'Pride and Prejudice'])
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('austen')
  assert.deepEqual(await titles(a.page), ['Emma', 'Pride and Prejudice'])
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('italiano')
  assert.deepEqual(await titles(a.page), ['Emma'])
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('manners')
  assert.deepEqual(await titles(a.page), ['Emma'])
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('')

  // A list can be put in another order. What a book lacks, it is not sorted
  // by: it comes last, whichever way round.
  const order = a.page.getByLabel('Order')
  const way = a.page.locator('.tools .way')
  assert.deepEqual([await order.inputValue(), await way.isDisabled()], ['shelf', true])
  await order.selectOption('pages')
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice', 'Middlemarch', 'Emma'])
  await way.click()
  assert.equal(await way.getAttribute('aria-label'), 'Descending: the last first')
  assert.deepEqual(await titles(a.page), ['Middlemarch', 'Pride and Prejudice', 'Emma'])
  await order.selectOption('year')
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice', 'Middlemarch', 'Emma'])
  await order.selectOption('author')
  assert.deepEqual(await titles(a.page), ['Middlemarch', 'Emma', 'Pride and Prejudice'])
  await order.selectOption('rating')
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice', 'Emma', 'Middlemarch'])
  await order.selectOption('title')
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice', 'Middlemarch', 'Emma'])
  await shot(a.page, 'all')
  // Each list has its own order, and has it again when the books are opened anew.
  await view(a.page, 'Reading')
  assert.equal(await order.inputValue(), 'shelf')
  await a.page.reload()
  await a.page.locator('.sidebar').waitFor()
  await view(a.page, 'All books')
  assert.deepEqual([await order.inputValue(), await titles(a.page)], ['title', ['Pride and Prejudice', 'Middlemarch', 'Emma']])
  await way.click()
  assert.deepEqual(await titles(a.page), ['Emma', 'Middlemarch', 'Pride and Prejudice'])

  // A genre lists its books.
  await view(a.page, 'Romance')
  assert.deepEqual(await titles(a.page), ['Emma', 'Pride and Prejudice'])
  await a.page.locator('.books button.what', { hasText: 'Emma' }).click()
  await a.page.locator('.book .tags button.genre', { hasText: 'Comedy of manners' }).click()
  assert.deepEqual([await a.page.locator('.views li.selected .name').innerText(), await titles(a.page)], ['Comedy of manners', ['Emma']])
  // However a book writes a genre, it is one genre: its link opens the list of all its books.
  const emma = (await model(a.page, 'books', '', '', '')).find((each) => each.title === 'Emma')
  const all = ['title', 'authors', 'publisher', 'year', 'pages', 'isbn', 'language', 'genres', 'tags', 'rating', 'notes']
  const but = (...fields) => all.filter((field) => !fields.includes(field))
  await model(a.page, 'saveBook', emma.id, { genres: ['ROMANCE', 'Comedy of manners'], untouched: but('genres') })
  await a.page.locator('.books button.what', { hasText: 'Emma' }).click()
  await a.page.locator('.book .tags button.genre', { hasText: 'ROMANCE' }).click()
  assert.deepEqual([(await a.page.locator('.views li.selected .name').innerText()).toLowerCase(), await titles(a.page)], ['romance', ['Emma', 'Pride and Prejudice']])
  assert.equal(await a.page.locator('.views li.selected .count').innerText(), '2')
  // Only the genres were said: the rest of the book is as it was.
  await model(a.page, 'saveBook', emma.id, { genres: ['Romance', 'Comedy of manners'], untouched: but('genres') })
  assert.deepEqual([(await model(a.page, 'book', emma.id)).language, (await model(a.page, 'book', emma.id)).authors], ['Italiano', ['Jane Austen']])

  // A search is put together out of lines, each on something a book has.
  await view(a.page, 'Search')
  const box = a.page.locator('.searchbox')
  const words = () => box.locator('.words').innerText()
  assert.equal(await box.locator('.searchbox-head strong').innerText(), 'New search')
  assert.equal((await titles(a.page)).length, 3)
  // Groups go into groups as deep as a search is read, and no deeper: the innermost offers none.
  for (let i = 0; i < 7; i++) await box.getByRole('button', { name: '+ Group' }).first().click()
  assert.deepEqual([await box.locator('.q-group').count(), await box.getByRole('button', { name: '+ Group' }).count(), await box.getByRole('button', { name: '+ Condition' }).count()], [8, 7, 8])
  await box.locator('.q-group.nested > .q-head .q-remove').first().click()
  assert.equal(await box.locator('.q-group').count(), 1)
  await box.getByLabel('Where to look').selectOption('genre')
  assert.deepEqual(await box.getByLabel('Genre', { exact: true }).locator('option').allInnerTexts(), ['Choose a genre…', 'Classics', 'Comedy of manners', 'Fiction', 'Historical fiction', 'Romance'])
  await box.getByLabel('Genre', { exact: true }).selectOption('Classics')
  assert.deepEqual([await words(), await titles(a.page)], ['genre: Classics', ['Middlemarch', 'Pride and Prejudice']])
  await box.getByLabel('Where to look').selectOption('author')
  await box.getByLabel('Text to find').fill('austen')
  assert.deepEqual([await words(), await titles(a.page)], ['author: “austen”', ['Emma', 'Pride and Prejudice']])
  await box.getByRole('button', { name: '+ Condition' }).click()
  await box.getByLabel('Where to look').nth(1).selectOption('pages')
  await box.getByLabel('How to compare').selectOption('gt')
  await box.getByLabel('Number of pages').fill('400')
  assert.deepEqual([await words(), await titles(a.page)], ['author: “austen” AND pages > 400', ['Pride and Prejudice']])
  await box.getByRole('button', { name: 'OR', exact: true }).click()
  assert.deepEqual([await words(), await titles(a.page)], ['author: “austen” OR pages > 400', ['Emma', 'Middlemarch', 'Pride and Prejudice']])
  // It has an order of its own, and is saved with it under a name: a view.
  await order.selectOption('pages')
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice', 'Middlemarch', 'Emma'])
  assert.equal(await box.getByRole('button', { name: 'Save as view' }).isDisabled(), true)
  await box.getByLabel('Name of the view').fill('Austen or long')
  await shot(a.page, 'search')
  await box.getByRole('button', { name: 'Save as view' }).click()
  await box.waitFor({ state: 'hidden' })
  assert.deepEqual([await a.page.locator('.views li.selected .name').innerText(), (await counts(a.page))['Austen or long']], ['Austen or long', '3'])
  assert.equal(await a.page.locator('.saved .words').innerText(), 'author: “austen” OR pages > 400')
  assert.deepEqual([await order.inputValue(), await titles(a.page)], ['pages', ['Pride and Prejudice', 'Middlemarch', 'Emma']])
  // The view can be searched in, and its order changed: that is kept with it.
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('eliot')
  assert.deepEqual(await titles(a.page), ['Middlemarch'])
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('')
  await way.click()
  await eventually(async () => assert.deepEqual(await titles(a.page), ['Middlemarch', 'Pride and Prejudice', 'Emma']), 'the view is the other way round')
  // Its search is changed in the same form.
  await a.page.getByRole('button', { name: 'Edit search' }).click()
  assert.equal(await box.locator('.searchbox-head strong').innerText(), 'Edit view')
  assert.equal(await box.getByLabel('Name of the view').inputValue(), 'Austen or long')
  await box.getByRole('button', { name: 'AND', exact: true }).click()
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice'])
  await box.getByLabel('Name of the view').fill('Long Austen')
  await box.getByRole('button', { name: 'Save view' }).click()
  await box.waitFor({ state: 'hidden' })
  assert.deepEqual([(await counts(a.page))['Long Austen'], (await counts(a.page))['Austen or long']], ['1', undefined])
  assert.deepEqual((await model(a.page, 'views')).map((each) => [each.name, each.description, each.count, each.sort, each.descending]), [['Long Austen', 'author: “austen” AND pages > 400', 1, 'pages', true]])
  await view(a.page, 'All books')
  await saved(a.page)

  // A second device has it all, the cover too. The server has only ciphertext.
  const b = await device('b', booksOrigin)
  await signIn(b.page)
  await eventually(async () => assert.deepEqual(await titles(b.page), ['Pride and Prejudice']), 'the other device has the book being read')
  // The view too, in the order it was given; a shelf's order is each browser's own.
  await view(b.page, 'Long Austen')
  assert.deepEqual([await b.page.getByLabel('Order').inputValue(), await b.page.locator('.tools .way').getAttribute('aria-label'), await titles(b.page)], ['pages', 'Descending: the last first', ['Pride and Prejudice']])
  await view(b.page, 'All books')
  assert.equal(await b.page.getByLabel('Order').inputValue(), 'shelf')
  await view(b.page, 'Reading')

  // A form that is open while another device changes the book writes what
  // was changed in it and no more: the rest stays as the other device left it.
  const middlemarch = (await model(a.page, 'books', '', '', '')).find((each) => each.title === 'Middlemarch')
  await a.page.locator('.books button.what', { hasText: 'Middlemarch' }).click()
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await model(b.page, 'saveBook', middlemarch.id, { publisher: 'Blackwood', notes: 'Written there.', untouched: all.filter((field) => !['publisher', 'notes'].includes(field)) })
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.equal((await model(a.page, 'book', middlemarch.id)).publisher, 'Blackwood'), 'the change is here')
  await field(a.page, 'tags').fill('victorian')
  await field(a.page, 'notes').fill('Written here.')
  // What both changed is said before it is written over.
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.bookform .message', { hasText: 'Changed on another device while this form was open: the notes.' }).waitFor()
  assert.equal((await model(a.page, 'book', middlemarch.id)).notes, 'Written there.')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.bookform').waitFor({ state: 'detached' })
  const merged = await model(a.page, 'book', middlemarch.id)
  assert.deepEqual([merged.publisher, merged.tags, merged.notes, merged.genres], ['Blackwood', ['victorian'], 'Written here.', GENRES_OF_MIDDLEMARCH])
  // A form that is left without a word, as when the page closes, keeps what
  // was typed, but nobody said to write over the other device: what both
  // changed stays as that device left it, warned of or not.
  for (const warn of [false, true]) {
    const there = `Written there, ${warn ? 'again' : 'once more'}.`
    // The other device has all there is before it writes: this is about the form, not about two edits at once.
    await saved(a.page)
    await sync(b.page)
    await eventually(async () => assert.deepEqual((await model(b.page, 'book', middlemarch.id)).tags, ['victorian']), 'the other device is up to date')
    await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
    await model(b.page, 'saveBook', middlemarch.id, { notes: there, untouched: all.filter((field) => field !== 'notes') })
    await saved(b.page)
    await sync(a.page)
    await eventually(async () => assert.equal((await model(a.page, 'book', middlemarch.id)).notes, there), 'the notes are here')
    await field(a.page, 'notes').fill('Typed here, and left.')
    await field(a.page, 'year').fill(warn ? '1872' : '1871')
    await field(a.page, 'publisher').fill(warn ? 'Blackwood and Sons' : 'Blackwood & Sons')
    if (warn) {
      await a.page.getByRole('button', { name: 'Save', exact: true }).click()
      await a.page.locator('dialog.bookform .message', { hasText: 'Changed on another device while this form was open: the notes.' }).waitFor()
    }
    await a.page.evaluate(() => window.dispatchEvent(new Event('pagehide')))
    await a.page.locator('dialog.bookform').waitFor({ state: 'detached' })
    const left = await model(a.page, 'book', middlemarch.id)
    assert.deepEqual([left.notes, left.year, left.publisher, left.tags], [there, warn ? '1872' : '1871', warn ? 'Blackwood and Sons' : 'Blackwood & Sons', ['victorian']])
  }
  await a.page.locator('button.up').click()
  // The same of a view: renamed here while its search was changed there, it has the new name and the new search.
  await view(a.page, 'Long Austen')
  await a.page.getByRole('button', { name: 'Edit search' }).click()
  const [long] = await model(b.page, 'views')
  long.query.items[1].value = '300'
  await model(b.page, 'saveView', long.id, { query: long.query })
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.equal((await model(a.page, 'views'))[0].description, 'author: “austen” AND pages > 300'), 'the search is here')
  await a.page.locator('.searchbox').getByLabel('Name of the view').fill('Austen, long')
  await a.page.locator('.searchbox').getByRole('button', { name: 'Save view' }).click()
  await a.page.locator('.searchbox').waitFor({ state: 'hidden' })
  assert.deepEqual((await model(a.page, 'views')).map((each) => [each.name, each.description, each.sort, each.descending]), [['Austen, long', 'author: “austen” AND pages > 300', 'pages', true]])
  await view(a.page, 'All books')
  await saved(a.page)
  await sync(b.page)
  await b.page.locator('.books img.cover').waitFor()
  await b.page.locator('.books button.what').click()
  await b.page.locator('.book .quotes blockquote', { hasText: 'a truth universally acknowledged' }).waitFor()
  assert.equal(await b.page.getByLabel('Page read to').inputValue(), '120')

  // The book is finished on one device while a quote is added on the
  // other: both hold, with no conflict copy.
  await a.context.setOffline(true)
  await view(a.page, 'Reading')
  await a.page.locator('.books button.what').click()
  await a.page.getByRole('button', { name: 'Finished' }).click()
  assert.equal(await standing(a.page), 'Finished today')
  await b.page.getByLabel('Add a quote').fill('Till this moment I never knew myself.')
  await b.page.getByRole('button', { name: 'Add quote' }).click()
  await b.page.locator('.book .quotes blockquote', { hasText: 'knew myself' }).waitFor()
  await saved(b.page)
  await a.context.setOffline(false)
  await saved(a.page)
  await sync(b.page)
  for (const { page } of [a, b]) {
    await eventually(async () => {
      const merged = await model(page, 'book', book.id)
      assert.deepEqual([merged.status, merged.quotes, merged.timesRead, merged.conflictOf], ['read', 2, 1, null])
    }, 'both changes hold')
    assert.equal((await model(page, 'books', '', '', '')).length, 3)
  }
  await eventually(async () => assert.equal(await standing(b.page), 'Finished today'), 'the other device shows it read')

  // Read again, and finished again: each time is kept. What was done to
  // the readings can be undone.
  await a.page.getByRole('button', { name: 'Read again' }).click()
  assert.equal(await standing(a.page), 'Reading since today')
  assert.equal(await a.page.getByLabel('Page read to').inputValue(), '')
  await a.page.getByRole('button', { name: 'Finished' }).click()
  assert.equal(await standing(a.page), 'Finished today · read 2 times')
  await a.page.locator('.toast').getByRole('button', { name: 'Undo' }).click()
  assert.equal(await standing(a.page), 'Reading since today')
  await a.page.getByRole('button', { name: 'Put back' }).click()
  assert.equal(await standing(a.page), 'Finished today')
  await a.page.getByRole('button', { name: 'Read again' }).click()
  await a.page.getByRole('button', { name: 'Finished' }).click()
  assert.equal((await model(a.page, 'book', book.id)).timesRead, 2)
  // The form has every reading with its days; one is taken out there, and
  // the other is given the day it began.
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  assert.equal(await a.page.locator('.readingsfield li').count(), 2)
  await a.page.getByRole('button', { name: 'Remove reading 2' }).click()
  await a.page.getByLabel('Started, reading 1').fill('2020-02-01')
  await a.page.getByLabel('Finished, reading 1').fill('2020-03-15')
  await field(a.page, 'notes').fill('Better every time.')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await eventually(async () => {
    const edited = await model(a.page, 'book', book.id)
    assert.deepEqual([edited.timesRead, edited.readings.map((reading) => [reading.start, reading.finish, reading.done]), edited.finished, edited.notes], [1, [['2020-02-01', '2020-03-15', true]], '2020-03-15', 'Better every time.'])
  }, 'the readings are as the form had them')
  assert.equal(await a.page.locator('.book .notes').innerText(), 'Better every time.')

  // The quotes of every book are in one place, and can be searched.
  await view(a.page, 'Quotes')
  assert.equal(await a.page.locator('.quotes.all blockquote').count(), 2)
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('knew myself')
  assert.deepEqual(await a.page.locator('.quotes.all blockquote').allInnerTexts(), ['Till this moment I never knew myself.'])
  await a.page.locator('.quotes.all button.source').click()
  assert.equal(await a.page.locator('.book .info .title').innerText(), 'Pride and Prejudice')
  // A quote is changed, and one is deleted and brought back.
  await a.page.getByRole('button', { name: 'Edit quote: Till this moment' }).click()
  await a.page.getByLabel('Quote', { exact: true }).fill('Till this moment I never knew myself!')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('.book .quotes blockquote', { hasText: 'knew myself!' }).waitFor()
  await a.page.getByRole('button', { name: 'Delete quote: Till this moment' }).click()
  assert.equal(await a.page.locator('.book .quotes blockquote').count(), 1)
  await a.page.locator('.toast').getByRole('button', { name: 'Undo' }).click()
  assert.equal(await a.page.locator('.book .quotes blockquote').count(), 2)

  // A tag lists its books.
  await a.page.locator('.book button.tag', { hasText: '#classics' }).click()
  assert.deepEqual(await titles(a.page), ['Pride and Prejudice'])
  assert.equal(await a.page.locator('.views li.selected .name').innerText(), '#classics')
  assert.match(await a.page.locator('.books .meta').innerText(), /Read · Finished /)

  // Half stars are a setting of the account, off at first: a star is one button, and a whole one.
  await a.page.locator('.books button.what').click()
  assert.equal(await a.page.locator('.book .rate button').count(), 5)
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  assert.deepEqual(await field(a.page, 'rating').locator('option').evaluateAll((options) => options.map((option) => option.value)), ['0', '5', '4', '3', '2', '1'])
  await a.page.locator('dialog.bookform').getByRole('button', { name: 'Close' }).click()
  await a.page.getByRole('button', { name: 'Settings' }).click()
  await a.page.getByLabel('Half stars').check()
  await a.page.locator('dialog.settings').getByRole('button', { name: 'Close' }).click()
  // With it, a star has two halves, and the left one is half a star.
  assert.equal(await a.page.locator('.book .rate button').count(), 10)
  await a.page.getByRole('button', { name: '3.5 stars', exact: true }).click()
  assert.equal((await model(a.page, 'book', book.id)).rating, 3.5)
  assert.deepEqual(await Promise.all(['3 stars', '3.5 stars', '4 stars'].map((name) => a.page.getByRole('button', { name, exact: true }).getAttribute('aria-pressed'))), ['true', 'true', 'false'])
  assert.equal(await a.page.locator('.book .rate .half').count(), 1)
  // The form offers the halves too.
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  assert.equal(await field(a.page, 'rating').inputValue(), '3.5')
  await field(a.page, 'rating').selectOption('4.5')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await eventually(async () => assert.equal((await model(a.page, 'book', book.id)).rating, 4.5), 'four and a half stars')
  // A list draws the half, and a search counts it.
  await a.page.locator('button.up').click()
  assert.equal(await a.page.locator('.books .stars').getAttribute('aria-label'), '4.5 of 5 stars')
  assert.equal(await a.page.locator('.books .stars .half').count(), 1)
  await shot(a.page, 'half-stars')
  const starred = (cmp, value) => model(a.page, 'list', { query: { kind: 'group', op: 'and', not: false, items: [{ kind: 'cond', field: 'rating', cmp, not: false, value }] } })
  assert.deepEqual([(await starred('eq', '4.5')).length, (await starred('gt', '4,5')).length, (await starred('ge', '4')).length], [1, 0, 1])
  // The setting is the account's: the other device has it, and takes it away again.
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await model(b.page, 'settings')).halfStars, true), 'the other device gives half stars too')
  // A form that is open then offers what the account allows now, and keeps what was typed in it.
  const ratings = () => field(a.page, 'rating').locator('option').evaluateAll((options) => options.map((option) => option.value))
  await a.page.locator('.books button.what').click()
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  assert.deepEqual(await ratings(), ['0', '5', '4.5', '4', '3.5', '3', '2.5', '2', '1.5', '1', '0.5'])
  await field(a.page, 'publisher').fill('Typed meanwhile')
  await model(b.page, 'setHalfStars', false)
  await saved(b.page)
  await sync(a.page)
  // Whole stars only, then; but the half the book has stays, and is shown.
  await eventually(async () => assert.deepEqual(await ratings(), ['0', '5', '4.5', '4', '3', '2', '1']), 'the open form offers whole stars only')
  assert.deepEqual([await field(a.page, 'rating').inputValue(), await field(a.page, 'publisher').inputValue()], ['4.5', 'Typed meanwhile'])
  await eventually(async () => assert.equal(await a.page.locator('.book .rate button').count(), 5), 'a star is one button again')
  assert.deepEqual([(await model(a.page, 'book', book.id)).rating, await a.page.locator('.book .rate .half').count()], [4.5, 1])
  // A form that changes something else leaves the half as it is.
  await field(a.page, 'publisher').fill('Penguin')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await eventually(async () => assert.deepEqual([(await model(a.page, 'book', book.id)).publisher, (await model(a.page, 'book', book.id)).rating], ['Penguin', 4.5]), 'the half star is kept')
  // The settings, while they are open, show the setting as another device leaves it.
  await a.page.getByRole('button', { name: 'Settings' }).click()
  assert.equal(await a.page.getByLabel('Half stars').isChecked(), false)
  await model(b.page, 'setHalfStars', true)
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.equal(await a.page.getByLabel('Half stars').isChecked(), true), 'the open settings follow')
  await model(b.page, 'setHalfStars', false)
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.equal(await a.page.getByLabel('Half stars').isChecked(), false), 'and follow back')
  await a.page.locator('dialog.settings').getByRole('button', { name: 'Close' }).click()

  // Photos are kept with a book as they were taken. What is no picture is not.
  const wide = readFileSync(join(root, 'app-web/src/books/icon-512.png'))
  await a.page.getByLabel('Photos to add').setInputFiles([
    { name: 'page.png', mimeType: 'image/png', buffer: picture },
    { name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('no picture') },
    { name: 'spine.png', mimeType: 'image/png', buffer: wide },
  ])
  await eventually(async () => assert.equal(await a.page.locator('.book .photos .thumb').count(), 2), 'two photos are added')
  await eventually(async () => assert.match(await a.page.locator('.photobar .message').innerText(), /^notes\.txt was not added: A photo is a JPEG/), 'the text file is refused')
  await saved(a.page)
  // The server has them sealed: a chunk each, and neither is the picture.
  assert.deepEqual(chunks().map((chunk) => chunk.length).sort((x, y) => x - y), [picture.length + 41, wide.length + 41])
  assert.ok(chunks().every((chunk) => !chunk.includes(picture.subarray(0, 8)) && !chunk.includes(Buffer.from('IHDR'))))
  const [first, second] = await model(a.page, 'photosOf', book.id)
  assert.deepEqual([first.mime, first.size, first.bookTitle, second.size], ['image/png', picture.length, 'Pride and Prejudice', wide.length])
  // A small picture of each is in the grid; the photo itself opens large, as it was sent.
  assert.ok((await a.page.locator('.book .photos img').first().getAttribute('src')).startsWith('data:image/jpeg;base64,'))
  await a.page.getByRole('button', { name: 'Photo 1 of 2' }).click()
  assert.equal(await shownWidth(a.page), 192)
  assert.deepEqual(await opened(a.page, first.id), [...picture])
  assert.equal(await a.page.locator('dialog.photo a.button').getAttribute('download'), 'Pride and Prejudice 1.png')
  await a.page.getByRole('button', { name: 'Next photo' }).click()
  await a.page.locator('dialog.photo strong', { hasText: 'Photo 2 of 2' }).waitFor()
  assert.equal(await shownWidth(a.page), 512)
  await shot(a.page, 'photo')
  await a.page.locator('dialog.photo').getByRole('button', { name: 'Close' }).click()
  await shot(a.page, 'book-photos')
  // The list says how many photos a book has, and all photos are in one place, each leading to its book.
  await a.page.locator('button.up').click()
  assert.match(await a.page.locator('.books .meta').innerText(), / · 2 quotes · 2 photos$/)
  assert.equal((await counts(a.page)).Photos, '2')
  await view(a.page, 'Photos')
  assert.equal(await a.page.locator('.photos.all .thumb').count(), 2)
  await shot(a.page, 'photos')
  await a.page.locator('.photos.all .of').first().click()
  assert.equal(await a.page.locator('.book .info .title').innerText(), 'Pride and Prejudice')

  // The other device has the small pictures with the sync, and fetches a photo when it is opened.
  await sync(b.page)
  await view(b.page, 'Photos')
  await eventually(async () => assert.equal(await b.page.locator('.photos.all .thumb').count(), 2), 'the other device has the photos')
  // The newest first: the wide one.
  await b.page.locator('.photos.all .thumb').first().click()
  assert.equal(await shownWidth(b.page), 512)
  assert.equal(await b.page.locator('dialog.photo .of').innerText(), 'Pride and Prejudice')
  // Without a connection, the photo that was opened shows again; one that never was says why not.
  await b.context.setOffline(true)
  await b.page.getByRole('button', { name: 'Next photo' }).click()
  await b.page.locator('dialog.photo .hint', { hasText: 'The photo could not be fetched: the server cannot be reached.' }).waitFor({ timeout: 20000 })
  assert.equal(await b.page.locator('dialog.photo img.small').count(), 1)
  await b.page.getByRole('button', { name: 'Previous photo' }).click()
  assert.equal(await shownWidth(b.page), 512)
  await b.context.setOffline(false)
  await b.page.getByRole('button', { name: 'Next photo' }).click()
  assert.equal(await shownWidth(b.page), 192)
  assert.deepEqual(await opened(b.page, first.id), [...picture])
  await b.page.locator('dialog.photo').getByRole('button', { name: 'Close' }).click()
  // A browser that has no room to keep a photo for offline shows it all the same, and says what is missing.
  await b.page.evaluate(async () => {
    await caches.delete('mysync-offline-files')
    window.cachePut = Cache.prototype.put
    Cache.prototype.put = () => Promise.reject(new DOMException('No room', 'QuotaExceededError'))
  })
  await b.page.locator('.photos.all .thumb').first().click()
  assert.equal(await shownWidth(b.page), 512)
  assert.match(await b.page.locator('dialog.photo .hint').innerText(), /^This browser has no room to keep the photo for offline/)
  assert.match(await b.page.locator('dialog.photo a.button').getAttribute('href'), /^blob:/)
  assert.deepEqual(await b.page.evaluate(async (id) => (await window.mybooks.books.photo(id)).kept, second.id), false)
  await b.page.evaluate(() => { Cache.prototype.put = window.cachePut })
  assert.deepEqual(await b.page.evaluate(async (id) => (await window.mybooks.books.photo(id)).kept, second.id), true)
  await b.page.locator('dialog.photo').getByRole('button', { name: 'Close' }).click()

  // A photo is deleted for good, and the server lets go of what it kept of it.
  await a.page.getByRole('button', { name: 'Photo 1 of 2' }).click()
  await a.page.locator('dialog.photo img:not(.small)').waitFor()
  await a.page.locator('dialog.photo').getByRole('button', { name: 'Delete' }).click()
  await a.page.locator('dialog.photo strong', { hasText: 'Photo 1 of 1' }).waitFor()
  assert.equal(await shownWidth(a.page), 512)
  await a.page.locator('dialog.photo').getByRole('button', { name: 'Close' }).click()
  assert.equal(await a.page.locator('.book .photos .thumb').count(), 1)
  await saved(a.page)
  await eventually(async () => assert.deepEqual(chunks().map((chunk) => chunk.length), [wide.length + 41]), 'the deleted photo is gone from the server')
  // Nothing of a photo is sent while this browser cannot store which chunks it sends: they could never be removed again.
  let posted = 0
  const counting = (route) => {
    if (route.request().method() === 'POST') posted += 1
    return route.continue()
  }
  await a.page.route('**/v1/objects/*', counting)
  await a.page.evaluate(() => {
    const { records } = window.mybooks.books
    window.applyRecords = records.apply
    records.apply = () => Promise.reject(Error('no room'))
  })
  await a.page.getByLabel('Photos to add').setInputFiles([{ name: 'unsaved.png', mimeType: 'image/png', buffer: picture }])
  await eventually(async () => assert.match(await a.page.locator('.photobar .message').innerText(), /^unsaved\.png was not added: Changes cannot be saved in this browser \(no room\)\. A photo is not sent while that is so\.$/), 'the photo is not sent')
  assert.deepEqual([posted, chunks().length, await a.page.locator('.book .photos .thumb').count()], [0, 1, 1])
  await a.page.evaluate(() => {
    window.mybooks.books.records.apply = window.applyRecords
    return window.mybooks.books.persist()
  })
  await a.page.unroute('**/v1/objects/*', counting)
  // An upload that the server stops half way leaves nothing there: what it took of it is removed again.
  posted = 0
  const stopping = (route) => (route.request().method() === 'POST' && ++posted >= 2
    ? route.fulfill({ status: 507, headers: { 'access-control-allow-origin': '*' }, body: '' })
    : route.continue())
  await a.page.route('**/v1/objects/*', stopping)
  await a.page.getByLabel('Photos to add').setInputFiles([{ name: 'large.png', mimeType: 'image/png', buffer: Buffer.concat([wide, Buffer.alloc(4 * 1024 * 1024)]) }])
  await eventually(async () => assert.match(await a.page.locator('.photobar .message').innerText(), /^large\.png was not added: File storage unavailable or damaged \(HTTP 507\)/), 'the upload is stopped')
  assert.equal(posted, 2)
  await a.page.unroute('**/v1/objects/*', stopping)
  await eventually(async () => assert.deepEqual(chunks().map((chunk) => chunk.length), [wide.length + 41]), 'what the server took of the stopped upload is removed')
  assert.deepEqual([await a.page.locator('.book .photos .thumb').count(), JSON.parse(await a.page.evaluate(() => window.mybooks.books.replica.file_removals()))], [1, []])
  // Close the page mid-upload while another photo waits to sync. Repeat with a change
  // on the other device, so the server refuses cleanup until the browser catches up.
  for (const behind of [false, true]) {
    if (behind) {
      await view(a.page, '#classics')
      await a.page.locator('.books button.what').click()
    }
    const room = chunks().length + 1
    let closed = false
    // Hold sync back until the restart. Then, as on a full server, only writes need room.
    const full = async (route) => {
      if (closed) {
        if (!route.request().postDataJSON().changes.length || chunks().length <= room) return route.continue()
        // Let the new tab read the upload list before the refusal so it tries cleanup first.
        await a.page.evaluate(() => window.mybooks.books.chunks.knowing)
      }
      return route.fulfill({ status: 507, headers: { 'access-control-allow-origin': '*' }, contentType: 'application/json', body: '{"error":"the account is full"}' })
    }
    await a.page.route('**/v1/sync', full)
    if (behind) {
      await model(b.page, 'saveBook', emma.id, { publisher: 'Edited elsewhere', untouched: but('publisher') })
      await saved(b.page)
      assert.notEqual((await model(a.page, 'book', emma.id)).publisher, 'Edited elsewhere')
    }
    await a.page.getByLabel('Photos to add').setInputFiles([{ name: 'waiting.png', mimeType: 'image/png', buffer: picture }])
    await eventually(async () => assert.equal(await a.page.locator('.book .photos .thumb').count(), 2), 'a photo is added, and waits to sync')
    const waiting = (await model(a.page, 'photosOf', book.id))[1].id
    // The next one: its first chunk is taken, its second gets no answer.
    posted = 0
    const hanging = (route) => (route.request().method() === 'POST' && ++posted >= 2 ? undefined : route.continue())
    await a.page.route('**/v1/objects/*', hanging)
    await a.page.getByLabel('Photos to add').setInputFiles([{ name: 'large.png', mimeType: 'image/png', buffer: Buffer.concat([wide, Buffer.alloc(4 * 1024 * 1024)]) }])
    await eventually(async () => assert.deepEqual([posted, chunks().length], [2, room + 1]), 'the server has a chunk of the upload')
    // While it is under way nothing of it is removed, whatever the server refuses.
    await sync(a.page)
    assert.equal(chunks().length, room + 1)
    const answers = []
    const record = (response) => {
      if (response.request().method() !== 'POST') return
      if (response.url().endsWith('/v1/sync')) answers.push(response.request().postDataJSON().changes.length ? response.status() : 'fetch')
      if (response.url().endsWith('/objects/remove')) answers.push(response.status())
    }
    a.page.on('response', record)
    closed = true
    await a.page.reload()
    await a.page.unroute('**/v1/objects/*', hanging)
    await a.page.locator('.sidebar').waitFor()
    await eventually(async () => assert.equal(chunks().length, room), 'what the upload left is removed, with the sync still refused')
    await eventually(async () => assert.equal(await a.page.evaluate(() => window.mybooks.books.unsent), 0), 'and the photo that waited is sent')
    a.page.off('response', record)
    await a.page.unroute('**/v1/sync', full)
    assert.deepEqual(answers, behind ? [507, 409, 'fetch', 204, 200] : [507, 204, 200])
    assert.deepEqual(await a.page.evaluate(() => JSON.parse(window.mybooks.books.replica.file_removals())), [])
    if (behind) assert.equal((await model(a.page, 'book', emma.id)).publisher, 'Edited elsewhere')
    await sync(b.page)
    await eventually(async () => assert.equal((await model(b.page, 'photosOf', book.id)).length, 2), 'the other device has it')
    assert.deepEqual(await opened(b.page, waiting), [...picture])
    // That photo goes again: the book is left with one.
    await model(a.page, 'deletePhoto', waiting)
    await saved(a.page)
    await eventually(async () => assert.deepEqual(chunks().map((chunk) => chunk.length), [wide.length + 41]), 'and the server keeps one photo')
  }
  await sync(b.page)
  await sync(b.page)
  await eventually(async () => assert.equal(await b.page.locator('.photos.all .thumb').count(), 1), 'and from the other device')
  await view(b.page, 'All books')
  await view(a.page, '#classics')

  // Deleted, a book waits in the bin with its quotes, and comes back with them.
  await a.page.locator('.books button.what').click()
  await a.page.getByRole('button', { name: 'Delete', exact: true }).click()
  await eventually(async () => assert.equal((await counts(a.page)).Bin, '1'), 'the book is in the bin')
  assert.deepEqual([(await counts(a.page)).Quotes, (await counts(a.page)).Photos], ['', ''])
  await view(a.page, 'Bin')
  assert.match(await a.page.locator('.books .binned .meta').innerText(), / · with 2 quotes · with 1 photo$/)
  await a.page.getByRole('button', { name: 'Restore: Pride and Prejudice' }).click()
  await eventually(async () => assert.deepEqual([(await counts(a.page)).Bin, (await counts(a.page)).Quotes, (await counts(a.page)).Photos], [undefined, '2', '1']), 'the book is back')
  // Emptying the bin takes the book, its quotes and its cover for good, on every device.
  await model(a.page, 'trashBook', book.id)
  await view(a.page, 'Bin')
  await a.page.getByRole('button', { name: 'Empty bin' }).click()
  await saved(a.page)
  await sync(b.page)
  for (const { page } of [a, b]) {
    await eventually(async () => {
      assert.deepEqual((await model(page, 'books', '', '', '')).map((each) => each.title), ['Emma', 'Middlemarch'])
      assert.deepEqual([(await model(page, 'quotes', '')).length, (await model(page, 'bin')).length, (await model(page, 'quoteBin')).length], [0, 0, 0])
    }, 'the book is gone for good')
  }
  // Its photo went with it, and the server keeps nothing of it.
  await eventually(async () => assert.deepEqual([(await model(a.page, 'photos')).length, chunks().length], [0, 0]), 'the photo is gone from the server')

  // The export has every book, readable without mysync.
  const exported = JSON.parse(await model(a.page, 'exportJson'))
  assert.deepEqual([exported.format, exported.version, exported.books.map((each) => [each.title, each.status, each.language, each.genres])], ['mybooks', 1, [['Emma', 'read', 'Italiano', ['Romance', 'Comedy of manners']], ['Middlemarch', 'want', '', GENRES_OF_MIDDLEMARCH]]])
  assert.deepEqual(exported.views.map((each) => [each.name, each.search, each.sort, each.descending]), [['Austen, long', 'author: “austen” AND pages > 300', 'pages', true]])

  // A view is deleted; the books are not.
  await view(a.page, 'Austen, long')
  await a.page.locator('.books .none', { hasText: 'No book fits this view.' }).waitFor()
  await a.page.getByRole('button', { name: 'Edit search' }).click()
  await a.page.getByRole('button', { name: 'Delete view' }).click()
  await eventually(async () => assert.equal((await counts(a.page))['Austen, long'], undefined), 'the view is gone')
  assert.deepEqual([await a.page.locator('.views li.selected .name').innerText(), await titles(a.page)], ['All books', ['Emma', 'Middlemarch']])
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await counts(b.page))['Austen, long'], undefined), 'the view is gone from the other device')

  // A narrow screen shows the shelves or the books, one at a time.
  await b.page.setViewportSize({ width: 390, height: 780 })
  await b.page.getByRole('button', { name: 'Back to the shelves' }).click()
  await view(b.page, 'All books')
  assert.deepEqual(await titles(b.page), ['Emma', 'Middlemarch'])
  await shot(b.page, 'narrow')
  await b.page.setViewportSize({ width: 1100, height: 700 })

  // Goodreads CSV is previewed before writing anything, then syncs once.
  const beforeImport = asked.length
  const importCsv = async (csv = 'Book Id,Title,Author,Exclusive Shelf,Date Read,My Rating\n42,Persuasion,Jane Austen,read,2025/03/04,4.25\n') => {
    await a.page.getByRole('button', { name: 'Settings' }).click()
    const picker = a.page.waitForEvent('filechooser')
    await a.page.getByRole('button', { name: 'Choose a file…' }).click()
    await (await picker).setFiles({
      name: 'goodreads.csv', mimeType: 'text/csv',
      buffer: Buffer.from(csv),
    })
  }
  await importCsv()
  const preview = a.page.locator('dialog.settings')
  await preview.getByText('1 book in this file.').waitFor()
  assert.match(await preview.innerText(), /0 to read · 0 reading · 1 read/)
  assert.match(await preview.innerText(), /nearest half star/)
  await preview.getByRole('button', { name: 'Close' }).click()
  assert.equal((await model(a.page, 'books', '', '', '')).length, 2)
  await importCsv()
  await preview.getByRole('button', { name: 'Import 1 book' }).click()
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => {
    const imported = (await model(b.page, 'books', 'read', '', 'Persuasion'))[0]
    assert.deepEqual([imported?.rating, imported?.finished], [4.5, '2025-03-04'])
  }, 'the imported book reaches the other device')
  await importCsv()
  await preview.getByRole('button', { name: 'Nothing new to import', disabled: true }).waitFor()
  assert.doesNotMatch(await preview.innerText(), /false/)
  await preview.getByRole('button', { name: 'Close' }).click()

  // A plain import stays local. Later, on the other device, backfill the
  // cover by title and author without changing the book or touching manual entries.
  assert.equal(asked.length, beforeImport)
  const settings = b.page.locator('dialog.settings')
  await b.page.getByRole('button', { name: 'Settings' }).click()
  const find = settings.getByRole('button', { name: 'Find missing covers' })
  await find.click()
  await settings.getByText('1 of 1 checked · 0 saved').waitFor()
  const query = new URL(asked.at(-1).url)
  assert.equal(query.searchParams.get('title'), 'Persuasion')
  assert.equal(query.searchParams.get('author'), 'Jane Austen')
  assert.equal(asked.at(-1).headers.authorization, undefined)
  assert.equal(asked.at(-1).headers.cookie, undefined)
  // Stop a retry before it can change the book. A new run can still find it.
  await find.click()
  await settings.getByRole('button', { name: 'Stop finding covers' }).click()
  await settings.getByText(/Stopped\./).waitFor()
  assert.equal((await model(b.page, 'books', 'read', '', 'Persuasion'))[0].cover, '')
  byWords.Persuasion = [{ title: 'Persuasion', author_name: ['Jane Austen'], cover_i: 1742 }]
  await find.click()
  await settings.getByText('1 of 1 checked · 1 saved').waitFor()
  assert.equal(await find.isDisabled(), true)
  assert.equal(asked.at(-1).url, 'https://covers.openlibrary.org/b/id/1742-L.jpg?default=false')
  await settings.getByRole('button', { name: 'Close' }).click()
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.ok((await model(a.page, 'books', 'read', '', 'Persuasion'))[0]?.cover), 'a cover syncs back')

  // The import dialog can start the same search for only the books just added.
  byWords[`isbn:${pride}`] = [{ title: 'Pride and Prejudice', cover_i: 891 }]
  await importCsv(`Title,Author,ISBN13\nPride and Prejudice,Jane Austen,${pride}\n`)
  await preview.getByLabel('Find covers after import', { exact: false }).check()
  await preview.getByRole('button', { name: 'Import 1 book' }).click()
  await eventually(async () => assert.ok((await model(a.page, 'books', '', '', 'Pride and Prejudice'))[0]?.cover), 'cover fetched on import')
  assert.equal(new URL(asked.at(-2).url).searchParams.get('q'), `isbn:${pride}`)
  await saved(a.page)
  await sync(b.page)

  // Several books are chosen in a list and deleted together, and taken back together.
  {
    await view(a.page, 'All books')
    const all = ['Emma', 'Middlemarch', 'Persuasion', 'Pride and Prejudice']
    const tick = (title) => a.page.getByRole('checkbox', { name: new RegExp(title) })
    const bar = a.page.locator('.selectbar')
    const ticked = () => a.page.locator('.books [aria-checked=true] .title').allInnerTexts()
    await eventually(async () => assert.deepEqual((await titles(a.page)).sort(), all), 'four books are listed')
    assert.equal(await bar.innerText().then((text) => text.replace(/\s+/g, ' ')), '4 books Select')
    await bar.getByRole('button', { name: 'Select', exact: true }).click()
    assert.equal(await bar.getByRole('button', { name: 'Delete selected' }).isDisabled(), true)
    await tick('Emma').click()
    // The row stays in place, so that the keys go on from it.
    await a.page.keyboard.press('Space')
    assert.deepEqual(await ticked(), [])
    await a.page.keyboard.press('Space')
    await tick('Persuasion').click()
    assert.deepEqual((await ticked()).sort(), ['Emma', 'Persuasion'])
    assert.equal(await bar.locator('strong').innerText(), '2 selected')
    // A sync draws the list again and leaves the choice; a book that is no longer listed is not chosen any more.
    await sync(a.page)
    await shot(a.page, 'select')
    assert.deepEqual((await ticked()).sort(), ['Emma', 'Persuasion'])
    await a.page.getByRole('searchbox', { name: 'Search' }).fill('emma')
    assert.equal(await bar.locator('strong').innerText(), '1 selected')
    await a.page.getByRole('searchbox', { name: 'Search' }).fill('')
    assert.deepEqual(await ticked(), ['Emma'])
    // With Shift, everything from the one before; then all, and none.
    await bar.getByRole('button', { name: 'Select all 4' }).click()
    await bar.getByRole('button', { name: 'Select none' }).click()
    const order = await titles(a.page)
    await a.page.locator('.books button.what').nth(2).click()
    await a.page.locator('.books button.what').nth(0).click({ modifiers: ['Shift'] })
    assert.deepEqual(await ticked(), order.slice(0, 3))
    await bar.getByRole('button', { name: 'Delete selected' }).click()
    await a.page.locator('.toast', { hasText: '3 books moved to the bin.' }).waitFor()
    assert.deepEqual([await titles(a.page), (await counts(a.page)).Bin, await bar.locator('strong').isVisible()], [order.slice(3), '3', false])
    await saved(a.page)
    await sync(b.page)
    await eventually(async () => assert.equal((await model(b.page, 'bin')).length, 3), 'they are in the bin on the other device')
    await a.page.locator('.toast').getByRole('button', { name: 'Undo' }).click()
    assert.deepEqual([(await titles(a.page)).sort(), (await counts(a.page)).Bin], [all, undefined])
    // A book that got into the bin before the list was drawn again is left there by Undo.
    const [early] = await model(a.page, 'books', '', '', 'Emma')
    await bar.getByRole('button', { name: 'Select', exact: true }).click()
    await bar.getByRole('button', { name: 'Select all 4' }).click()
    await a.page.evaluate((id) => window.mybooks.books.replica.trash_book(id, 1_700_000_000_000), early.id)
    await bar.getByRole('button', { name: 'Delete selected' }).click()
    await a.page.locator('.toast', { hasText: '3 books moved to the bin.' }).waitFor()
    await a.page.locator('.toast').getByRole('button', { name: 'Undo' }).click()
    assert.deepEqual((await model(a.page, 'bin')).map((each) => [each.title, each.trashedAt]), [['Emma', 1_700_000_000_000]])
    await model(a.page, 'restoreBook', early.id)
    // Another list starts with nothing chosen, and an open book has no such line.
    await bar.getByRole('button', { name: 'Select', exact: true }).click()
    await bar.getByRole('button', { name: 'Select all 4' }).click()
    await view(a.page, 'Read')
    assert.deepEqual([await ticked(), await bar.getByRole('button', { name: 'Select', exact: true }).isVisible()], [[], true])
    await a.page.locator('.books button.what').first().click()
    await a.page.locator('.book .info .title').waitFor()
    assert.equal(await bar.isVisible(), false)
    await saved(a.page)
    await sync(b.page)
    await eventually(async () => assert.equal((await model(b.page, 'books', '', '', '')).length, 4), 'they are back on the other device')
  }

  // Signing out says first what the server has not got, and leaves nothing
  // of the account's data in the browser.
  const leaving = await b.context.newPage()
  let question = ''
  leaving.on('dialog', (dialog) => { question = dialog.message(); dialog.accept() })
  await leaving.goto(`${site}/account/`)
  const signOut = leaving.getByRole('button', { name: 'Sign out', exact: true })
  await signOut.waitFor()
  await b.context.setOffline(true)
  await model(b.page, 'saveBook', null, { title: 'Not sent', authors: [], publisher: '', year: '', pages: null, isbn: '', tags: [], rating: null, notes: '' })
  await eventually(async () => assert.equal(await b.page.evaluate(() => window.mybooks.books.unsent), 1), 'one change waits')
  await signOut.click()
  await b.page.getByRole('button', { name: 'Sign in' }).waitFor()
  assert.match(question, /1 change to your books/)
  await b.context.setOffline(false)
  await leaving.close()
  await eventually(async () => assert.deepEqual(await b.page.evaluate(async () => [(await indexedDB.databases()).length, Object.keys(JSON.parse(localStorage.getItem('mysync.session'))).sort(), localStorage.getItem('mysync.books.orders')]), [0, ['server', 'username'], null]), 'nothing of the account is left')

  console.log('books e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  for (const web of webs) web.close()
  rmSync(dir, { recursive: true, force: true })
}
