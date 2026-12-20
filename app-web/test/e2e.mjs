import { createHmac } from 'node:crypto'
// End-to-end test: two browsers, the web app on one origin and a real server
// on another, as in production.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/e2e.mjs
//
// Set SHOTS to a folder to keep screenshots.
import { execFileSync, spawn } from 'node:child_process'
import { mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { extname, join, normalize } from 'node:path'
import assert from 'node:assert/strict'
import { chromium } from 'playwright'

const root = new URL('../..', import.meta.url).pathname
const port = 18000 + Math.floor(Math.random() * 1000)
const api = `http://127.0.0.1:${port}`
const origin = `http://localhost:${port + 1000}`
const dir = mkdtempSync(join(tmpdir(), 'mysync-e2e-'))
const shots = process.env.SHOTS
const binary = process.env.MYSYNC_BIN || join(root, 'target/debug/mysync')

// The web app, from a plain static file server.
const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm', '.svg': 'image/svg+xml', '.png': 'image/png', '.webmanifest': 'application/manifest+json' }
// Set to cut the web app's host off, as when there is no connection.
let webDown = false
const web = createServer((request, response) => {
  if (webDown) return request.socket.destroy()
  const path = normalize(new URL(request.url, origin).pathname).replace(/\/$/, '/index.html')
  try {
    const body = readFileSync(join(root, 'app-web/dist', path))
    response.writeHead(200, { 'content-type': types[extname(path)] || 'application/octet-stream' }).end(body)
  } catch {
    response.writeHead(404).end()
  }
}).listen(port + 1000, '127.0.0.1')

// The server, told to accept browsers from that origin only.
const server = spawn(binary, [], {
  env: { ...process.env, MYSYNC_LISTEN: `127.0.0.1:${port}`, MYSYNC_DATA: join(dir, 'db.sqlite'), MYSYNC_OBJECTS: join(dir, 'objects'), MYSYNC_ORIGINS: origin, MYSYNC_REGISTRATION: 'first' },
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
const password = 'correct horse battery'
// Writes the editor's text into the store and waits until the server has everything.
const saved = async (page) => {
  await page.evaluate(async () => {
    const notes = window.mysync.notes
    notes.flush()
    for (let i = 0; i < 100 && (notes.unsent || notes.syncing); i++) {
      await notes.syncNow()
      await new Promise((r) => setTimeout(r, 50))
    }
    if (notes.unsent) throw new Error('changes were not sent')
  })
  await page.locator('.status', { hasText: 'All changes saved' }).waitFor()
}
const noteTexts = (page) => page.evaluate(() => window.mysync.notes.list().map((n) => n.text).sort())
// Waits until the editor's list offers this choice and will take a key: for
// its first 75 ms the list ignores Enter, which then starts a new line.
const offered = async (page, choice) => {
  await page.locator('.cm-tooltip-autocomplete li', { hasText: choice }).waitFor()
  await page.waitForTimeout(150)
}
const type = async (page, text) => {
  await page.locator('.cm-content').click()
  await page.keyboard.press('Control+End')
  await page.keyboard.type(text)
}
// Changes the open note the way typing would: in the editor, then saved.
const replace = (page, from, to) =>
  page.evaluate(([from, to]) => {
    const { notes, editor } = window.mysync
    editor.merge(editor.text().replace(from, to))
    notes.flush()
  }, [from, to])
const sync = (page) => page.evaluate(() => window.mysync.notes.syncNow())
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

async function device(name) {
  const context = await browser.newContext({ viewport: { width: 1100, height: 700 } })
  const page = await context.newPage()
  page.on('pageerror', (error) => { throw new Error(`${name}: ${error.message}`) })
  page.on('console', (m) => m.type() === 'error' && !/Failed to load resource|ERR_INTERNET_DISCONNECTED/.test(m.text()) && console.error(`${name} console:`, m.text()))
  await page.goto(`${origin}/notes/`)
  return { context, page }
}

try {
  // Device A creates the account and a note.
  const a = await device('A')
  // Nothing is sent to an address that is not encrypted: signing in there says why, at once.
  await a.page.getByLabel('Server').fill('http://192.168.1.5:3000')
  await a.page.getByLabel('Username').fill('ada')
  await a.page.getByLabel('Password', { exact: true }).fill('not sent anywhere')
  const sent = []
  const watch = (request) => sent.push(request.url())
  a.page.on('request', watch)
  await a.page.getByRole('button', { name: 'Sign in' }).click()
  await a.page.getByText('This server’s address is not encrypted (http://), so nothing is sent to it.').waitFor()
  a.page.off('request', watch)
  assert.deepEqual(sent.filter((url) => url.includes('192.168.1.5')), [])
  await a.page.getByLabel('Username').fill('')
  await a.page.getByLabel('Password', { exact: true }).fill('')
  await a.page.getByLabel('Server').fill(api)
  await a.page.getByLabel('Server').blur()
  await a.page.getByRole('button', { name: 'Create an account' }).click()
  await a.page.getByLabel('Username').fill('davide')
  await a.page.getByLabel('Password', { exact: true }).fill(password)
  await a.page.getByLabel('Repeat password').fill(password)
  await a.page.getByRole('button', { name: 'Create account' }).click()
  await a.page.getByRole('button', { name: 'New note' }).first().click()
  await type(a.page, '# Shopping\nmilk\nbread\neggs\napples\n')
  await saved(a.page)
  if (shots) await a.page.screenshot({ path: join(shots, '1-note.png') })

  // Registration closed itself after the first account.
  assert.equal((await (await fetch(`${api}/v1/info`)).json()).registration_open, false)

  // Device B signs in and sees it.
  const b = await device('B')
  await b.page.getByLabel('Server').fill(api)
  await b.page.getByLabel('Username').fill('Davide')
  await b.page.getByLabel('Password', { exact: true }).fill(password)
  await b.page.getByRole('button', { name: 'Sign in' }).click()
  // A note without a title is listed as Untitled, with the start of its text.
  assert.equal(await b.page.locator('.notes .title').innerText(), 'Untitled')
  assert.match(await b.page.locator('.notes .preview-line').innerText(), /^# Shopping milk/)
  await b.page.locator('.notes li button').click()
  assert.deepEqual(await noteTexts(b.page), ['# Shopping\nmilk\nbread\neggs\napples\n'])

  // A wrong password is refused.
  const c = await device('C')
  await c.page.getByLabel('Server').fill(`${api}/`)
  await c.page.getByLabel('Username').fill('davide')
  await c.page.getByLabel('Password', { exact: true }).fill('not the password')
  await c.page.getByRole('button', { name: 'Sign in' }).click()
  await c.page.getByText('Wrong username or password.').waitFor()
  await c.context.close()

  // A change on B shows up in A's open editor.
  await type(b.page, 'cheese\n')
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.match(await a.page.locator('.cm-content').innerText(), /cheese/), 'A sees the change from B')

  // Offline edits to different lines are merged.
  await a.context.setOffline(true)
  await b.context.setOffline(true)
  await replace(a.page, 'milk', 'oat milk')
  await replace(b.page, 'apples', 'green apples')
  await a.page.locator('.status[data-kind="waiting"]').waitFor()
  await a.context.setOffline(false)
  await b.context.setOffline(false)
  await sync(a.page); await saved(a.page)
  await sync(b.page); await saved(b.page)
  await sync(a.page)
  const merged = '# Shopping\noat milk\nbread\neggs\ngreen apples\ncheese\n'
  await eventually(async () => assert.deepEqual(await noteTexts(a.page), [merged]), 'A has the merged note')
  assert.deepEqual(await noteTexts(b.page), [merged])
  await eventually(async () => assert.match(await b.page.locator('.cm-content').innerText(), /oat milk/), 'B shows the merge in its editor')

  // Offline edits to the same line: both versions are kept.
  await a.context.setOffline(true)
  await b.context.setOffline(true)
  await replace(a.page, 'bread', 'rye bread')
  await replace(b.page, 'bread', 'white bread')
  await a.context.setOffline(false)
  await b.context.setOffline(false)
  await sync(a.page); await saved(a.page)
  await sync(b.page); await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.equal((await noteTexts(a.page)).length, 2), 'A has both versions')
  const both = await noteTexts(a.page)
  assert.deepEqual(both, await noteTexts(b.page))
  assert.ok(both.some((t) => t.includes('rye bread')) && both.some((t) => t.includes('white bread')))
  await b.page.locator('.badge', { hasText: 'Conflict copy' }).waitFor()
  await b.page.locator('.notes li', { hasText: 'Conflict copy' }).locator('button').click()
  await b.page.locator('.banner').waitFor()
  if (shots) await b.page.screenshot({ path: join(shots, '2-conflict.png') })

  // A reload keeps the session and the notes.
  await a.page.reload()
  await a.page.locator('.notes .title').first().waitFor()
  assert.equal((await noteTexts(a.page)).length, 2)

  // The history has the earlier versions and can restore one.
  await a.page.locator('.notes li:not(:has(.badge)) button').first().click()
  await a.page.getByRole('button', { name: 'History' }).click()
  await eventually(async () => assert.ok((await a.page.locator('.versions li').count()) >= 3), 'history lists versions')
  await a.page.locator('.versions li button').last().click()
  assert.match(await a.page.locator('.preview pre').innerText(), /^# Shopping\nmilk/)
  assert.equal(await a.page.locator('.versions li .what').last().innerText(), 'Created')
  if (shots) await a.page.screenshot({ path: join(shots, '3-history.png') })
  await a.page.getByRole('button', { name: 'Restore this version' }).click()
  await saved(a.page)
  assert.ok((await noteTexts(a.page)).includes('# Shopping\nmilk\nbread\neggs\napples\n'))

  // A title and tags travel too; tags added on two devices at once are combined.
  await a.page.getByLabel('Title').fill('Groceries')
  await a.page.getByLabel('Add a tag').fill('#Home')
  await a.page.getByLabel('Add a tag').press('Enter')
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.ok(await b.page.locator('.notes .title', { hasText: 'Groceries' }).count()), 'B sees the title')
  await b.page.locator('.notes li', { hasText: 'Groceries' }).locator('button').click()
  assert.equal(await b.page.getByLabel('Title').inputValue(), 'Groceries')
  await a.context.setOffline(true)
  await b.context.setOffline(true)
  for (const [page, tag] of [[a.page, 'weekly'], [b.page, 'food']]) {
    await page.getByLabel('Add a tag').fill(tag)
    await page.getByLabel('Add a tag').press('Enter')
  }
  await a.context.setOffline(false)
  await b.context.setOffline(false)
  await saved(a.page)
  await saved(b.page)
  await sync(a.page)
  const tagsOf = (page) => page.evaluate(() => window.mysync.notes.list().find((n) => n.title === 'Groceries').tags.slice().sort())
  await eventually(async () => assert.deepEqual(await tagsOf(a.page), ['food', 'home', 'weekly']), 'A has all three tags')
  // Whichever device reached the server first only learns of the other's tag on its next sync.
  await sync(b.page)
  await eventually(async () => assert.deepEqual(await tagsOf(b.page), ['food', 'home', 'weekly']), 'B has all three tags')
  await eventually(async () => assert.equal(await a.page.locator('.pane .chip').count(), 3), 'A shows the merged tags')
  // Choosing a tag in the sidebar narrows the list.
  assert.equal(await a.page.locator('.notes li button').count(), 2)
  await a.page.locator('.tagbar button', { hasText: 'food' }).click()
  assert.equal(await a.page.locator('.notes li button').count(), 1)
  if (shots) await a.page.screenshot({ path: join(shots, '5-title-tags.png') })
  await a.page.locator('.tagbar button', { hasText: 'All' }).click()

  // The tag field suggests known tags; the arrow keys and a click both pick one.
  await a.page.locator('.notes li:has(.badge) button').click()
  await a.page.getByLabel('Add a tag').fill('o')
  assert.deepEqual(await a.page.locator('.tag-menu li').allInnerTexts().then((t) => t.map((x) => x.split('\n')[0])), ['food', 'home', 'Create o'])
  await a.page.locator('.tag-menu li', { hasText: 'home' }).click()
  await a.page.getByLabel('Add a tag').press('ArrowDown')
  await a.page.getByLabel('Add a tag').press('Enter')
  await eventually(async () => assert.deepEqual(await a.page.locator('.pane .chip').allInnerTexts().then((t) => t.map((x) => x.replace(/\W/g, ''))), ['home', 'food']), 'both tags were picked')
  if (shots) { await a.page.getByLabel('Add a tag').fill('w'); await a.page.screenshot({ path: join(shots, '6-tag-menu.png') }); await a.page.getByLabel('Add a tag').fill('') }
  await saved(a.page)

  // The spelling setting applies at once and follows the account to other devices.
  assert.equal(await a.page.locator('.cm-content').getAttribute('spellcheck'), 'true')
  await a.page.getByRole('button', { name: 'Settings' }).click()
  if (shots) await a.page.screenshot({ path: join(shots, '7-settings.png') })
  await a.page.getByLabel('Spelling and autocorrect').uncheck()
  await a.page.getByRole('button', { name: 'Close' }).click()
  assert.equal(await a.page.locator('.cm-content').getAttribute('spellcheck'), 'false')
  assert.equal(await a.page.locator('.cm-content').getAttribute('autocorrect'), 'off')
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal(await b.page.locator('.cm-content').getAttribute('spellcheck'), 'false'), 'B follows the setting')
  assert.equal(await b.page.evaluate(() => window.mysync.notes.list().length), 2, 'settings are not listed as a note')

  // Linking: "[[" offers the other notes; the text stores the target's id and
  // the editor shows its title, so a rename needs nothing; the target lists
  // where it is linked from.
  const groceriesId = await a.page.evaluate(() => window.mysync.notes.list().find((n) => n.title === 'Groceries').id)
  await type(a.page, '\nsee [[Gro')
  await offered(a.page, 'Groceries')
  await a.page.keyboard.press('Enter')
  await eventually(async () => { const t = await a.page.evaluate(() => window.mysync.editor.text()); assert.ok(t.endsWith(`see [[${groceriesId}]]`), JSON.stringify(t.slice(-80)) + ' ' + groceriesId) }, 'the link was inserted by id')
  assert.equal(await a.page.locator('.cm-notelink').innerText(), 'Groceries')
  if (shots) await a.page.screenshot({ path: join(shots, '8-link.png') })
  await a.page.locator('.cm-notelink').click()
  await eventually(async () => assert.equal(await a.page.getByLabel('Title').inputValue(), 'Groceries'), 'the link opens the note')
  assert.match(await a.page.locator('.backlinks').innerText(), /Linked from Untitled/)
  await a.page.getByLabel('Title').fill('Food list')
  await a.page.getByLabel('Title').press('Enter')
  await a.page.locator('.backlinks button').click()
  assert.equal(await a.page.locator('.cm-notelink').innerText(), 'Food list')
  // A link can also create its target; Backspace removes a link whole.
  await type(a.page, ' and [[Recipes')
  await offered(a.page, 'New note “Recipes”')
  await a.page.keyboard.press('Enter')
  await eventually(async () => assert.deepEqual(await a.page.locator('.cm-notelink').allInnerTexts(), ['Food list', 'Recipes']), 'the new note is linked')
  assert.equal(await a.page.evaluate(() => window.mysync.notes.list().filter((n) => n.title === 'Recipes').length), 1)
  await a.page.keyboard.press('Backspace')
  assert.equal(await a.page.locator('.cm-notelink').count(), 1)
  await a.page.evaluate(() => { const { notes } = window.mysync; notes.trash(notes.list().find((n) => n.title === 'Recipes').id); notes.emptyBin() })
  await saved(a.page)
  // Links written the old way, by title, are turned into links by id.
  assert.equal(await a.page.evaluate((id) => {
    const { notes } = window.mysync
    const other = notes.list().find((n) => n.id !== id)
    notes.patch(other.id, { text: other.text + '\nold [[food LIST]] and [[Nothing]]' })
    notes.convertTitleLinks()
    return notes.get(other.id).text.endsWith(`old [[${id}]] and [[Nothing]]`)
  }, groceriesId), true)
  await a.page.reload()
  await a.page.locator('.notes .title').first().waitFor()
  await saved(a.page)

  // A search is put together from conditions and groups, and can be saved as a view.
  const shownTitles = (page) => page.locator('.notes li .title').allInnerTexts()
  const box = a.page.locator('.searchbox')
  await a.page.getByRole('button', { name: 'New search' }).click()
  await box.getByLabel('Text to find').fill('MILK')
  assert.equal((await shownTitles(a.page)).length, 2, 'both notes mention milk')
  await box.getByRole('button', { name: '+ Condition' }).click()
  await box.getByLabel('Where to look').nth(1).selectOption('tag')
  await box.getByLabel('Tag', { exact: true }).selectOption('weekly')
  assert.deepEqual(await shownTitles(a.page), ['Food list'])
  await box.getByRole('button', { name: 'NOT' }).nth(1).click()
  assert.deepEqual(await shownTitles(a.page), ['Untitled'])
  await box.getByRole('button', { name: 'OR', exact: true }).click()
  assert.equal((await shownTitles(a.page)).length, 2, 'milk OR NOT weekly')
  await box.getByRole('button', { name: 'AND', exact: true }).click()
  await box.getByRole('button', { name: '+ Group' }).click()
  const nested = box.locator('.q-group.nested')
  await nested.getByLabel('Where to look').selectOption('title')
  await nested.getByLabel('Text to find').fill('zzz')
  assert.deepEqual(await shownTitles(a.page), [])
  await nested.getByRole('button', { name: 'NOT' }).first().click()
  assert.deepEqual(await shownTitles(a.page), ['Untitled'])
  assert.ok(await box.getByRole('button', { name: 'Save as view' }).isDisabled())
  await box.getByLabel('Name of the view').fill('Leftovers')
  if (shots) await a.page.screenshot({ path: join(shots, '12-search.png') })
  await box.getByRole('button', { name: 'Save as view' }).click()
  await box.waitFor({ state: 'hidden' })
  assert.equal(await a.page.locator('.tagbar li.selected .name').innerText(), 'Leftovers')
  assert.deepEqual(await shownTitles(a.page), ['Untitled'])
  if (shots) await a.page.screenshot({ path: join(shots, '13-view.png') })
  await saved(a.page)
  await sync(b.page)
  await b.page.locator('.tagbar li:has(.name:text-is("Leftovers")) button').first().click()
  assert.deepEqual(await shownTitles(b.page), ['Untitled'])
  await b.page.locator('.tagbar li button', { hasText: 'All notes' }).click()
  // A view can be opened again, changed and deleted.
  await a.page.getByRole('button', { name: 'Edit the view Leftovers' }).click()
  assert.equal(await box.locator('.q-cond').count(), 3)
  assert.equal(await box.getByLabel('Name of the view').inputValue(), 'Leftovers')
  a.page.once('dialog', (dialog) => dialog.accept())
  await box.getByRole('button', { name: 'Delete view' }).click()
  await a.page.locator('.tagbar .label').first().waitFor({ state: 'detached' })
  assert.equal((await shownTitles(a.page)).length, 2)
  await saved(a.page)
  // A search can also count a note's tags and the characters of its title.
  await a.page.getByRole('button', { name: 'New search' }).click()
  await box.getByLabel('Where to look').selectOption('tagcount')
  await box.getByLabel('Number of tags').fill('2')
  assert.deepEqual(await shownTitles(a.page), ['Untitled'])
  await box.getByLabel('How to compare').selectOption('gt')
  assert.deepEqual(await shownTitles(a.page), ['Food list'])
  await box.getByLabel('Number of tags').pressSequentially('x')
  assert.equal(await box.getByLabel('Number of tags').inputValue(), '2', 'only digits are taken')
  await box.getByRole('button', { name: '+ Condition' }).click()
  await box.getByLabel('Where to look').nth(1).selectOption('titlelength')
  await box.getByLabel('How to compare').nth(1).selectOption('ge')
  await box.getByLabel('Number of characters').fill('10')
  assert.deepEqual(await shownTitles(a.page), [], '“Food list” has nine characters')
  await box.getByLabel('Number of characters').fill('9')
  assert.deepEqual(await shownTitles(a.page), ['Food list'])
  if (shots) await a.page.screenshot({ path: join(shots, '13b-search-counts.png') })
  await box.getByRole('button', { name: 'Close the search' }).click()
  assert.equal((await shownTitles(a.page)).length, 2)

  // Typing "/" offers the Markdown formatting, and the link to a note.
  await a.page.getByRole('button', { name: 'New note' }).first().click()
  await a.page.getByLabel('Title').fill('Slash')
  await a.page.locator('.cm-content').click()
  // The Find button opens the search within the note, and closes it again.
  await a.page.getByRole('button', { name: 'Find', exact: true }).click()
  await a.page.locator('.cm-search input[name=search]').waitFor()
  await a.page.keyboard.type('zz')
  if (shots) await a.page.screenshot({ path: join(shots, '11-find.png') })
  if (shots) { await a.page.emulateMedia({ colorScheme: 'dark' }); await a.page.screenshot({ path: join(shots, '11-find-dark.png') }); await a.page.emulateMedia({ colorScheme: 'light' }) }
  await a.page.getByRole('button', { name: 'Find', exact: true }).click()
  await a.page.locator('.cm-search').waitFor({ state: 'detached' })
  await a.page.keyboard.type('/')
  await offered(a.page, 'Heading 1')
  if (shots) await a.page.screenshot({ path: join(shots, '10-slash.png') })
  await a.page.keyboard.type('head')
  await a.page.waitForTimeout(300) // the menu takes a moment to follow the typing
  await a.page.keyboard.press('Enter')
  await a.page.keyboard.type('Big\nsome /bol')
  await offered(a.page, 'Bold')
  await a.page.keyboard.press('Enter')
  await a.page.keyboard.type('strong')
  await a.page.keyboard.press('End')
  await a.page.keyboard.type(' and/or 1/2 /quo')
  await offered(a.page, 'Quote')
  await a.page.keyboard.press('Enter')
  await a.page.keyboard.type(' /note')
  await offered(a.page, 'Link to a note')
  await a.page.keyboard.press('Enter')
  await offered(a.page, 'Food list')
  await a.page.keyboard.type('Food')
  await a.page.waitForTimeout(300) // the menu takes a moment to follow the typing
  await a.page.keyboard.press('Enter')
  await eventually(async () => assert.equal(await a.page.evaluate(() => window.mysync.editor.text()), `# Big\n> some **strong** and/or 1/2  [[${groceriesId}]]`), 'the slash commands wrote Markdown')
  // Pictures: one that is pasted, or chosen after "/", becomes a file in
  // Myfiles attached to the note. The text holds its id, and the editor
  // shows the picture in its place, on the other device too.
  const editorText = (page) => page.evaluate(() => window.mysync.editor.text())
  // A picture a note cannot show was refused, and said.
  const refused = async (page) => {
    await page.locator('.toast:not(.hidden)', { hasText: 'Only JPEG, PNG, GIF, WebP and AVIF' }).waitFor()
    await page.evaluate(() => document.querySelector('.toast').classList.add('hidden'))
  }
  await a.page.keyboard.type('\n')
  const unpictured = await editorText(a.page)
  await a.page.evaluate(async () => {
    const canvas = Object.assign(document.createElement('canvas'), { width: 40, height: 20 })
    canvas.getContext('2d').fillRect(0, 0, 40, 20)
    const blob = await new Promise((resolve) => canvas.toBlob(resolve, 'image/png'))
    const transfer = new DataTransfer()
    transfer.items.add(new File([blob], 'shot [1].png', { type: 'image/png' }))
    // What is no picture a note can show is left out.
    transfer.items.add(new File(['<svg xmlns="http://www.w3.org/2000/svg"/>'], 'drawing.svg', { type: 'image/svg+xml' }))
    document.querySelector('.cm-content').dispatchEvent(new ClipboardEvent('paste', { clipboardData: transfer, bubbles: true, cancelable: true }))
  })
  await refused(a.page)
  const pictureWidths = (page) => page.locator('.cm-image img').evaluateAll((pictures) => pictures.map((picture) => picture.naturalWidth))
  await eventually(async () => assert.deepEqual(await pictureWidths(a.page), [40]), 'the pasted picture is shown')
  const pictured = await editorText(a.page)
  assert.ok(pictured.startsWith(unpictured))
  assert.match(pictured.slice(unpictured.length), /^!\[shot \(1\)\.png\]\(mysync-file:[0-9a-f-]{36}\)$/)
  if (shots) await a.page.screenshot({ path: join(shots, '10b-picture.png') })
  // The file chooser is asked for before the menu is typed, not just
  // before Enter. The browser hands one over only once it was told to, and
  // the telling is not waited for: on a busy machine Enter got there first,
  // the chooser opened where nobody saw it, and this waited in vain.
  const choosing = a.page.waitForEvent('filechooser')
  await a.page.keyboard.type(' /pic')
  await offered(a.page, 'Picture')
  await a.page.keyboard.press('Enter')
  await (await choosing).setFiles({ name: 'dot.png', mimeType: 'image/png', buffer: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64') })
  await eventually(async () => assert.deepEqual(await pictureWidths(a.page), [40, 1]), 'the chosen picture is shown')
  await saved(a.page)
  // Both are files of the account, attached to this note.
  assert.deepEqual(await a.page.evaluate(() => {
    const { notes } = window.mysync
    const note = notes.list().find((each) => each.title === 'Slash').id
    return JSON.parse(notes.replica.files()).filter(({ fields }) => fields.links?.includes(note)).map(({ fields }) => fields.name).sort()
  }), ['dot.png', 'shot [1].png'])
  await sync(b.page)
  await b.page.locator('.notes li:has(.title:text-is("Slash")) button').click()
  await eventually(async () => assert.deepEqual(await pictureWidths(b.page), [40, 1]), 'the other device shows the pictures')
  // Backspace removes a picture whole, and one whose file is gone says so.
  await a.page.keyboard.press('Backspace')
  assert.equal(await editorText(a.page), `${pictured} `)
  await a.page.keyboard.type('![gone](mysync-file:00000000-0000-4000-8000-000000000000)')
  await eventually(async () => assert.equal(await a.page.locator('.cm-image.missing').innerText(), 'gone (picture not found)'), 'a picture without its file is marked')

  // Files given to the editor as the browser gives what is pasted or dropped.
  const dot = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='
  const give = (page, how, files) => page.evaluate(({ how, files }) => {
    const transfer = new DataTransfer()
    for (const { name, type = 'image/png', png, size, text = '' } of files) {
      const body = png ? Uint8Array.from(atob(png), (c) => c.charCodeAt(0)) : size ? new Uint8Array(size) : text
      transfer.items.add(new File([body], name, { type }))
    }
    const target = document.querySelector('.cm-content')
    const { right, bottom } = target.getBoundingClientRect()
    target.dispatchEvent(how === 'paste'
      ? new ClipboardEvent('paste', { clipboardData: transfer, bubbles: true, cancelable: true })
      : new DragEvent('drop', { dataTransfer: transfer, bubbles: true, cancelable: true, clientX: right - 5, clientY: bottom - 5 }))
  }, { how, files })
  const picture = (name) => new RegExp(`!\\[${name}\\]\\(mysync-file:[0-9a-f-]{36}\\)`).source
  // A "![" typed earlier on the line is no part of the picture that follows
  // it: it stays text, and Backspace takes the picture alone.
  await a.page.keyboard.type('\nStart ![pending text ')
  const started = await editorText(a.page)
  await give(a.page, 'paste', [{ name: 'dot.png', png: dot }])
  await eventually(async () => assert.match((await editorText(a.page)).slice(started.length), new RegExp(`^${picture('dot\\.png')}$`)), 'the picture went in after what was typed')
  assert.match(await a.page.locator('.cm-content').innerText(), /Start !\[pending text/)
  await a.page.keyboard.press('Backspace')
  assert.equal(await editorText(a.page), started)
  // A picture a note cannot show is refused whole. Pasted over a selection
  // it leaves the text as it is, and a dropped SVG does not go in as its source.
  await a.page.keyboard.press('Shift+Home')
  await give(a.page, 'paste', [{ name: 'photo.heic', type: 'image/heic', text: 'heic' }])
  await refused(a.page)
  assert.equal(await editorText(a.page), started)
  await give(a.page, 'drop', [{ name: 'drawing.svg', type: 'image/svg+xml', text: '<svg xmlns="http://www.w3.org/2000/svg"/>' }])
  await refused(a.page)
  await a.page.waitForTimeout(300) // left to the editor, the file would be read and put in a moment later
  assert.equal(await editorText(a.page), started)
  await a.page.keyboard.press('Control+End')

  // A picture that is on its way goes where it was asked for, whatever is
  // typed meanwhile. Sending is held up here to see that.
  let letGo = () => {}
  let held = Promise.resolve()
  const hold = () => { held = new Promise((resolve) => { letGo = resolve }) }
  let posts = 0
  await a.page.route('**/v1/objects/*', async (route) => {
    if (route.request().method() === 'POST') {
      posts++
      await held
    }
    await route.continue()
  })
  await a.page.keyboard.type('\n# Heading')
  const headed = await editorText(a.page)
  hold()
  await give(a.page, 'paste', [{ name: 'dot.png', png: dot }])
  await a.page.locator('.cm-image.waiting', { hasText: 'Adding dot.png' }).waitFor()
  await a.page.keyboard.type('\nCaption')
  const captioned = (await editorText(a.page)).slice(headed.length)
  letGo()
  await eventually(async () => assert.match((await editorText(a.page)).slice(headed.length), new RegExp(`^${picture('dot\\.png')}`)), 'the picture is after the heading')
  assert.equal((await editorText(a.page)).slice(headed.length).replace(new RegExp(picture('dot\\.png')), ''), captioned, 'what was typed meanwhile follows the picture')
  // Choosing the note that is open already keeps the pictures on their way
  // into it: both arrive, in the order they were given.
  await a.page.keyboard.type('\n')
  const paired = await editorText(a.page)
  hold()
  await give(a.page, 'paste', [{ name: 'one.png', png: dot }, { name: 'two.png', png: dot }])
  await a.page.locator('.cm-image.waiting', { hasText: 'Adding one.png' }).waitFor()
  await a.page.locator('.notes li:has(.title:text-is("Slash")) button').click()
  letGo()
  await eventually(async () => assert.match((await editorText(a.page)).slice(paired.length), new RegExp(`^${picture('one\\.png')}\\n${picture('two\\.png')}$`)), 'both pictures arrived in the note that stayed open')
  await saved(a.page)
  // Back to the list, as on a phone, with two pictures on their way: the
  // note is closed. The one being sent is a file of the note all the same,
  // the one behind it is not sent, and both are said. Neither goes into a
  // text nobody sees, to be gone without a word when the note is opened again.
  const whenLeft = await editorText(a.page)
  hold()
  posts = 0
  await give(a.page, 'paste', [{ name: 'left.png', png: dot }, { name: 'behind.png', png: dot }])
  await a.page.locator('.cm-image.waiting', { hasText: 'Adding left.png' }).waitFor()
  await a.page.locator('button.back').evaluate((button) => button.click())
  assert.equal(await a.page.locator('.shell').getAttribute('data-open'), 'list')
  letGo()
  const said = a.page.locator('.toast:not(.hidden)', { hasText: '“behind.png” was not sent' })
  await said.waitFor()
  assert.match(await said.innerText(), /“left\.png” is in Files, attached to the note, but not in its text/)
  assert.equal(posts, 1)
  await a.page.locator('.notes li:has(.title:text-is("Slash")) button').click()
  assert.equal(await editorText(a.page), whenLeft)
  assert.equal(await a.page.locator('.cm-image.waiting', { hasText: 'Adding' }).count(), 0)
  await a.page.unroute('**/v1/objects/*')
  await saved(a.page)

  // A picture the server stops taking half way leaves nothing behind: the
  // chunk it took is removed again, and does not count toward the account.
  const objects = () => readdirSync(join(dir, 'objects'), { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()).length
  const kept = objects()
  let chunks = 0
  await a.page.route('**/v1/objects/*', async (route) => {
    if (route.request().method() !== 'POST' || ++chunks < 2) return route.continue()
    await route.fulfill({ status: 507, headers: { 'access-control-allow-origin': origin } })
  })
  const whole = await editorText(a.page)
  await give(a.page, 'paste', [{ name: 'large.png', size: 6 * 1024 * 1024 }])
  await a.page.locator('.toast:not(.hidden)', { hasText: 'HTTP 507' }).waitFor()
  assert.equal(chunks, 2)
  assert.equal(await editorText(a.page), whole)
  await eventually(async () => assert.equal(objects(), kept), 'the server no longer keeps the chunk it took')
  assert.deepEqual(await a.page.evaluate(() => JSON.parse(window.mysync.notes.replica.file_removals())), [])
  await a.page.unroute('**/v1/objects/*')
  a.page.once('dialog', (dialog) => dialog.accept())
  await a.page.getByRole('button', { name: 'Delete' }).click()
  await saved(a.page)

  // The history tells a tag or title change apart from a text change, and shows them.
  await a.page.locator('.notes li:has(.title:text-is("Food list")) button').click()
  await a.page.getByRole('button', { name: 'History' }).click()
  await eventually(async () => assert.equal(await a.page.locator('.versions li .what').first().innerText(), 'Changed title'), 'history names the change')
  const changes = await a.page.locator('.versions li .what').allInnerTexts()
  assert.ok(changes.includes('Changed tags'), changes.join(' | '))
  await a.page.locator('.versions li button').first().click()
  assert.equal(await a.page.locator('.preview .title').innerText(), 'Food list')
  assert.equal(await a.page.locator('.preview .chip').count(), 3)
  if (shots) await a.page.screenshot({ path: join(shots, '9-history.png') })
  await a.page.getByRole('button', { name: 'Close' }).click()

  // Deleting on A removes it on B.
  await a.page.locator('.notes li:not(:has(.badge)) button').first().click()
  a.page.on('dialog', (dialog) => dialog.accept())
  await a.page.getByRole('button', { name: 'Delete' }).click()
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await noteTexts(b.page)).length, 1), 'B drops the deleted note')

  // It went to the bin, on both; B takes it back out, and A has it again.
  await a.page.getByText('is in the bin.').waitFor()
  await b.page.locator('.tagbar li:has(.name:text-is("Bin")) button').click()
  // The note deleted earlier is there too.
  assert.equal(await b.page.locator('.tagbar li:has(.name:text-is("Bin")) .count').innerText(), '2')
  await b.page.locator('.notes li:not(.bin-head) button').first().click()
  await b.page.getByText('In the bin.').waitFor()
  assert.equal(await b.page.getByRole('button', { name: 'Delete' }).isVisible(), false)
  if (shots) await b.page.screenshot({ path: join(shots, '17-bin.png') })
  await b.page.getByRole('button', { name: 'Restore' }).click()
  await saved(b.page)
  assert.equal(await b.page.locator('.tagbar li:has(.name:text-is("Bin")) .count').innerText(), '1')
  assert.equal((await noteTexts(b.page)).length, 2)
  await sync(a.page)
  await eventually(async () => assert.equal((await noteTexts(a.page)).length, 2), 'A sees the note restored')

  // Emptying the bin is what deletes for good.
  await b.page.getByRole('button', { name: 'Delete' }).click()
  await b.page.locator('.tagbar li:has(.name:text-is("Bin")) button').click()
  b.page.once('dialog', (dialog) => dialog.accept())
  await b.page.getByRole('button', { name: 'Empty bin' }).click()
  await saved(b.page)
  assert.equal(await b.page.locator('.tagbar li:has(.name:text-is("Bin"))').count(), 0)
  await sync(a.page)
  await eventually(async () => assert.equal((await noteTexts(a.page)).length, 1), 'A drops the note for good')
  assert.equal(await a.page.evaluate(() => window.mysync.notes.bin().length), 0)

  // A Standard Notes backup is imported once, with its tags, dates and links.
  const backup = JSON.stringify({ items: [
    { uuid: 'sn-1', content_type: 'Note', created_at: '2020-05-06T07:08:09.000Z', updated_at: '2021-01-01T00:00:00.000Z', content: { title: 'Old diary', text: 'Dear diary', references: [] } },
    { uuid: 'sn-2', content_type: 'Note', created_at: '2022-05-06T07:08:09.000Z', updated_at: '2022-06-01T00:00:00.000Z', content: { title: 'Index', noteType: 'super', references: [{ uuid: 'sn-1', content_type: 'Note' }], text: JSON.stringify({ root: { children: [{ type: 'paragraph', children: [{ type: 'text', text: 'See ', format: 0 }, { type: 'snbubble', itemUuid: 'sn-1' }] }] } }) } },
    { uuid: 'sn-3', content_type: 'Note', created_at: '2022-05-06T07:08:09.000Z', updated_at: '2022-06-01T00:00:00.000Z', content: { title: 'Binned', text: 'x', trashed: true, references: [] } },
    { uuid: 'sn-t', content_type: 'Tag', content: { title: 'Journal', references: [{ uuid: 'sn-1', content_type: 'Note' }] } },
  ] })
  const chooseBackup = async () => {
    await a.page.getByRole('button', { name: 'Settings' }).click()
    await a.page.getByLabel('Backup file').setInputFiles({ name: 'Standard Notes Backup and Import File.txt', mimeType: 'text/plain', buffer: Buffer.from(backup) })
  }
  await chooseBackup()
  await a.page.getByText('2 notes with 1 tag in this backup.').waitFor()
  await a.page.getByText('1 note in the trash will be skipped.').waitFor()
  if (shots) await a.page.screenshot({ path: join(shots, '14-import.png') })
  await a.page.getByRole('button', { name: 'Import 2 notes' }).click()
  await a.page.getByText('Imported 2 notes.').waitFor()
  const imported = await a.page.evaluate(() => window.mysync.notes.list().map((n) => ({ id: n.id, title: n.title, text: n.text, tags: n.tags, updatedAt: n.updatedAt })))
  const diary = imported.find((n) => n.title === 'Old diary')
  assert.deepEqual([diary.text, diary.tags, diary.updatedAt], ['Dear diary', ['journal'], Date.parse('2021-01-01T00:00:00.000Z')])
  assert.equal(imported.find((n) => n.title === 'Index').text, `See [[${diary.id}]]\n`)
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await noteTexts(b.page)).length, 3), 'B gets the imported notes')
  await chooseBackup()
  await a.page.getByRole('button', { name: 'Nothing new to import' }).waitFor()
  await a.page.getByRole('button', { name: 'Close' }).click()
  assert.equal((await noteTexts(a.page)).length, 3)

  // Phone-sized screen: list and note are separate views.
  await b.page.setViewportSize({ width: 390, height: 780 })
  if (shots) await b.page.screenshot({ path: join(shots, '4-phone.png') })
  // A long line in the list is cut short; it does not widen the page past the screen.
  const phone = await b.page.evaluate(() => {
    const shell = document.querySelector('.shell')
    const open = shell.dataset.open
    shell.dataset.open = 'list'
    const title = document.querySelector('.notes li .title')
    const text = title.textContent
    title.textContent = 'long '.repeat(200)
    const widths = [document.querySelector('.sidebar').offsetWidth, document.documentElement.scrollWidth]
    title.textContent = text
    shell.dataset.open = open
    return widths
  })
  assert.deepEqual(phone, [390, 390])

  // A new password signs the other device out; it signs in again with the new one.
  const newPassword = 'a brand new passphrase'
  // The password is the account's, changed on the account page; the notes' settings lead there.
  await a.page.getByRole('button', { name: 'Settings' }).click()
  assert.equal(await a.page.getByRole('button', { name: 'Change password…' }).count(), 0)
  await a.page.getByRole('link', { name: 'Open the account page' }).waitFor()
  await a.page.getByRole('button', { name: 'Close' }).click()
  const account = await a.context.newPage()
  await account.goto(`${origin}/account/`)
  await account.getByRole('button', { name: 'Change…' }).click()
  await account.getByLabel('Current password').fill('not the password')
  await account.getByLabel('New password', { exact: true }).fill(newPassword)
  await account.getByLabel('Repeat new password').fill(newPassword)
  await account.getByRole('button', { name: 'Change password', exact: true }).click()
  await account.getByText('The current password is not right.').waitFor()
  await account.getByLabel('Current password').fill(password)
  await account.getByRole('button', { name: 'Change password', exact: true }).click()
  await account.getByText('Your password is changed.').waitFor()
  await sync(a.page)
  await saved(a.page)
  // B may have synced on its own by now, and be on the sign-in screen already.
  await b.page.evaluate(() => window.mysync?.notes.syncNow()).catch(() => {})
  await b.page.getByText('Please sign in again.').waitFor()
  await b.page.getByLabel('Password', { exact: true }).fill(password)
  await b.page.keyboard.press('Enter')
  await b.page.getByText('Wrong username or password.').waitFor()
  await b.page.getByLabel('Password', { exact: true }).fill(newPassword)
  await b.page.keyboard.press('Enter')
  await b.page.locator('.notes .title').first().waitFor()
  assert.equal((await noteTexts(b.page)).length, 3, 'B still has its notes')

  // Two-step sign-in: turned on with a code from the authenticator app, then asked for.
  const codeAt = (secret, step) => {
    const counter = Buffer.alloc(8)
    counter.writeBigUInt64BE(BigInt(step))
    const digest = createHmac('sha1', secret).update(counter).digest()
    const offset = digest[19] & 15
    return String((digest.readUInt32BE(offset) & 0x7fffffff) % 1000000).padStart(6, '0')
  }
  await account.getByRole('button', { name: 'Turn on…' }).click()
  await account.getByLabel('Current password').fill(newPassword)
  await account.getByRole('button', { name: 'Continue' }).click()
  const key = (await account.locator('.secret').innerText()).replace(/\s/g, '')
  const bits = [...key].map((c) => 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'.indexOf(c).toString(2).padStart(5, '0')).join('')
  const secret = Buffer.from(bits.match(/.{8}/g).map((byte) => parseInt(byte, 2)))
  // Not across the turn of a 30-second step: each code works once, so the test uses neighbouring steps.
  while ((Date.now() / 1000) % 30 > 25) await new Promise((r) => setTimeout(r, 500))
  const step = Math.floor(Date.now() / 30000)
  if (shots) await account.screenshot({ path: join(shots, '15-two-step.png') })
  const turnOn = account.locator('dialog').getByLabel('Then enter the code the app shows')
  await turnOn.fill('000000')
  await account.getByRole('button', { name: 'Turn on', exact: true }).click()
  await account.getByText('That code is not right').waitFor()
  await turnOn.fill(codeAt(secret, step - 1))
  await account.getByRole('button', { name: 'Turn on', exact: true }).click()
  await account.getByText('Two-step sign-in is on.').waitFor()
  // Signing out is on the account page; the notes follow it.
  const leaving = await b.context.newPage()
  await leaving.goto(`${origin}/account/`)
  await leaving.getByRole('button', { name: 'Sign out', exact: true }).click()
  await leaving.close()
  await b.page.getByRole('button', { name: 'Sign in' }).waitFor()
  await b.page.getByLabel('Password', { exact: true }).fill(newPassword)
  await b.page.keyboard.press('Enter')
  await b.page.getByText('Enter the code from your authenticator app.').waitFor()
  await b.page.getByLabel('Code from your authenticator app').fill('000000')
  await b.page.keyboard.press('Enter')
  await b.page.getByText('That code is not right').waitFor()
  await b.page.getByLabel('Code from your authenticator app').fill(codeAt(secret, step))
  await b.page.keyboard.press('Enter')
  await b.page.locator('.notes .title').first().waitFor()
  await account.getByRole('button', { name: 'Turn off…' }).waitFor()
  await account.close()

  // Every note can be taken out as Markdown files in a zip.
  await a.page.getByRole('button', { name: 'Settings' }).click()
  const [download] = await Promise.all([a.page.waitForEvent('download'), a.page.getByRole('button', { name: 'Export…' }).click()])
  assert.match(download.suggestedFilename(), /^mysync-notes-\d{4}-\d\d-\d\d\.zip$/)
  const listing = 'import sys, zipfile, json; z = zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None; print(json.dumps({n: z.read(n).decode() for n in z.namelist()}))'
  const exported = JSON.parse(execFileSync('python3', ['-c', listing, await download.path()], { encoding: 'utf8' }))
  assert.deepEqual(Object.keys(exported).sort(), ['Index.md', 'Old diary.md', 'Untitled.md', 'mysync-notes.json'])
  assert.equal(JSON.parse(exported['mysync-notes.json']).settings.typingAssistance, false)
  assert.ok(exported['Index.md'].endsWith('See [[Old diary]]\n'), exported['Index.md'])
  assert.ok(exported['Old diary.md'].includes('tags: ["journal"]\ncreated: 2020-05-06T07:08:09.000Z'))

  // An open tab notices that a newer version of the app is out.
  const lookForUpdate = () => a.page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
  await lookForUpdate()
  await a.page.waitForTimeout(300)
  assert.equal(await a.page.locator('.update').isVisible(), false, 'this is the current version')
  await a.page.route('**/version.json', (route) => route.fulfill({ json: { build: 'main-NEWER.js style-NEWER.css' } }))
  await lookForUpdate()
  await a.page.getByText('A new version of mysync is ready.').waitFor()
  if (shots) await a.page.screenshot({ path: join(shots, '16-update.png') })
  await a.page.unroute('**/version.json')
  await a.page.getByRole('button', { name: 'Reload' }).click()
  await a.page.locator('.notes .title').first().waitFor()
  assert.equal(await a.page.locator('.update').isVisible(), false)

  // Several notes at once: tag them, untag some, bin one and take it back.
  const rows = a.page.locator('.notes li:not(.bin-head):not(.more) button')
  const bar = a.page.locator('.selectbar')
  const tagCount = (tag) => a.page.locator(`.tagbar li:has(.name:text-is("#${tag}")) .count`)
  await a.page.locator('.tagbar li:has(.name:text-is("All notes")) button').click()
  await bar.getByText('3 notes').waitFor()
  await bar.getByRole('button', { name: 'Select' }).click()
  assert.equal(await bar.getByRole('button', { name: 'Delete' }).isDisabled(), true)
  await bar.getByRole('button', { name: 'Select all 3' }).click()
  await bar.getByText('3 selected').waitFor()
  await bar.getByRole('button', { name: 'Add tag' }).click()
  await a.page.locator('dialog').getByLabel('Tag').fill(' #Bulk ')
  await a.page.keyboard.press('Enter')
  await a.page.getByText('#bulk added to 3 notes.').waitFor()
  assert.equal(await tagCount('bulk').innerText(), '3')

  await bar.getByRole('button', { name: 'Select' }).click()
  await rows.nth(0).click()
  await rows.nth(2).click({ modifiers: ['Shift'] })
  await bar.getByText('3 selected').waitFor()
  await rows.nth(1).click()
  await bar.getByText('2 selected').waitFor()
  if (shots) await a.page.screenshot({ path: join(shots, '18-select.png') })
  await bar.getByRole('button', { name: 'Remove tag' }).click()
  await a.page.locator('dialog select').selectOption('bulk')
  await a.page.locator('dialog').getByRole('button', { name: 'Remove tag' }).click()
  await a.page.getByText('#bulk removed from 2 notes.').waitFor()
  assert.equal(await tagCount('bulk').innerText(), '1')

  await a.page.locator('.tagbar li:has(.name:text-is("#bulk")) button').click()
  await bar.getByRole('button', { name: 'Select' }).click()
  await rows.nth(0).click()
  await bar.getByRole('button', { name: 'Delete' }).click()
  await a.page.getByText('1 note moved to the bin.').waitFor()
  assert.equal((await noteTexts(a.page)).length, 2)
  await a.page.locator('.tagbar li:has(.name:text-is("Bin")) button').click()
  await bar.getByRole('button', { name: 'Select' }).click()
  await bar.getByRole('button', { name: 'Select all 1' }).click()
  await bar.getByRole('button', { name: 'Restore' }).click()
  await a.page.getByText('1 note restored.').waitFor()
  assert.equal((await noteTexts(a.page)).length, 3)
  await saved(a.page)

  // A table keeps its text as typed; the editor lines its columns up, and Tab and Enter move through it.
  const table = '|  | service | backup |\n| --- | --- | --- |\n| music | apple |  |\n| passwords | bitwarden (self-hosted) | proton (manual) |'
  await a.page.locator('.tagbar li:has(.name:text-is("All notes")) button').click()
  await a.page.getByRole('complementary').getByRole('button', { name: 'New note' }).click()
  await a.page.getByLabel('Title').fill('Services')
  await a.page.locator('.cm-content').click()
  await a.page.keyboard.insertText(`Where things live:\n\n${table}`)
  await eventually(async () => assert.equal(await a.page.locator('.cm-line.cm-table').count(), 4), 'the table is recognised')
  const rowWidths = () => a.page.evaluate(() => [...document.querySelectorAll('.cm-line.cm-table')].map((line) => {
    const range = document.createRange()
    range.selectNodeContents(line)
    return Math.round(range.getBoundingClientRect().width)
  }))
  const widths = await rowWidths()
  assert.ok(widths.every((width) => Math.abs(width - widths[0]) <= 1), `rows are equally wide: ${widths}`)
  assert.equal(await a.page.evaluate(() => window.mysync.editor.text()), `Where things live:\n\n${table}`, 'lining up changes no text')
  if (shots) await a.page.screenshot({ path: join(shots, '19-table.png') })
  await a.page.keyboard.press('Control+End')
  await a.page.keyboard.press('Tab')
  await a.page.keyboard.type('email')
  await a.page.keyboard.press('Tab')
  await a.page.keyboard.type('icloud')
  await a.page.keyboard.press('Shift+Tab')
  await a.page.keyboard.type('!')
  await a.page.keyboard.press('Enter')
  await a.page.keyboard.type('x')
  await a.page.keyboard.press('Enter')
  await a.page.keyboard.press('Enter')
  await a.page.keyboard.type('after')
  assert.equal(await a.page.evaluate(() => window.mysync.editor.text()), `Where things live:\n\n${table}\n| email! | icloud |  |\n| x |  |  |\nafter`)
  await a.page.keyboard.type('\n\n/tab')
  await offered(a.page, 'Table')
  await a.page.keyboard.press('Enter')
  await a.page.keyboard.type('h')
  assert.ok((await a.page.evaluate(() => window.mysync.editor.text())).endsWith('after\n\n| h |  |\n| --- | --- |\n|  |  |'))
  await a.page.getByRole('button', { name: 'Delete' }).click()
  await saved(a.page)

  // With no connection at all the app still opens, from the copy the browser
  // keeps; what is written then is sent once the connection is back.
  await eventually(async () => assert.ok(await a.page.evaluate(() => navigator.serviceWorker.controller !== null)), 'the browser keeps a copy of the app')
  const before = await a.page.evaluate(() => window.mysync.notes.list().length)
  webDown = true
  await a.context.setOffline(true)
  await a.page.reload()
  await a.page.locator('.notes .title').first().waitFor()
  assert.equal(await a.page.evaluate(() => window.mysync.notes.list().length), before, 'the notes are there offline')
  await a.page.getByRole('button', { name: 'New note' }).first().click()
  await type(a.page, 'written with no connection')
  // Stored in the browser before the page goes: "Offline" was showing
  // already, so waiting for it would not wait for the write.
  await a.page.evaluate(() => { window.mysync.notes.flush(); return window.mysync.notes.writes })
  await a.page.locator('.status', { hasText: 'Offline — 1 change waiting' }).waitFor()
  if (shots) await a.page.screenshot({ path: join(shots, '17-offline.png') })
  await a.page.reload()
  await eventually(async () => assert.ok((await noteTexts(a.page)).includes('written with no connection')), 'the offline note survives a reload')
  // Close the tab before the editor debounce, with IndexedDB unable to
  // commit. Reopen offline to prove the server could not restore this edit.
  await a.page.evaluate(() => {
    window.mysync.notes.records.apply = async () => { throw Error('disk full') }
  })
  await a.page.getByRole('button', { name: 'New note' }).first().click()
  await type(a.page, 'recover after closing')
  const closed = a.page.waitForEvent('close')
  await a.page.close({ runBeforeUnload: true })
  await closed
  a.page = await a.context.newPage()
  await a.page.goto(`${origin}/notes/`)
  await eventually(async () => assert.ok((await noteTexts(a.page)).includes('recover after closing')), 'the interrupted edit survives tab closure')
  await a.page.evaluate(() => window.mysync.notes.writes)
  assert.equal(await a.page.evaluate(() => Object.keys(localStorage).some(key => key.startsWith('mysync.recovery.'))), false)
  // Leave a stale backup behind a newer IndexedDB commit. The tab dies
  // before cleanup and reopens with no server available to fix a rollback.
  await a.page.evaluate(async () => {
    const { notes } = window.mysync
    const id = notes.create({ text: 'earlier backup' })
    const key = Object.keys(localStorage).find(k => k.startsWith('mysync.recovery.'))
    if (!key) throw Error('missing recovery copy')
    const saved = localStorage.getItem(key)
    for (const method of ['setItem', 'removeItem']) {
      const original = Storage.prototype[method]
      Storage.prototype[method] = function (name, ...args) {
        if (name === key) throw new DOMException('storage unavailable', 'QuotaExceededError')
        return original.call(this, name, ...args)
      }
    }
    notes.patch(id, { text: 'newer committed edit' })
    if (!await notes.writes || localStorage.getItem(key) !== saved) throw Error('expected a stale backup')
  })
  await a.page.reload()
  await eventually(async () => assert.ok((await noteTexts(a.page)).includes('newer committed edit')), 'a stale copy cannot undo a commit')
  assert.ok(!(await noteTexts(a.page)).includes('earlier backup'))
  webDown = false
  await a.context.setOffline(false)
  await saved(a.page)
  // Installable: the page names a manifest, and the manifest an icon.
  const manifest = await (await fetch(`${origin}/notes/manifest.webmanifest`)).json()
  assert.equal((await fetch(`${origin}/notes/${manifest.icons[1].src}`)).status, 200)

  // A second tab takes over; the first one steps aside.
  const second = await a.context.newPage()
  await second.goto(`${origin}/notes/`)
  await second.locator('.notes .title').first().waitFor()
  await a.page.getByText('opened in another tab').waitFor()

  console.log('e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  web.close()
  rmSync(dir, { recursive: true, force: true })
}
