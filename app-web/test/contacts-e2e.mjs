// End-to-end test of the contacts: the notes app and the contacts as two
// folders of one site, and a real server on an origin of its own, as in
// production.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/contacts-e2e.mjs
//
// Set SHOTS to a folder to keep screenshots.
import { spawn } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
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
const contactsOrigin = `${site}/contacts/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-contacts-e2e-'))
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
  env: { ...process.env, MYSYNC_LISTEN: `127.0.0.1:${port}`, MYSYNC_DATA: join(dir, 'db.sqlite'), MYSYNC_ORIGINS: site, MYSYNC_REGISTRATION: 'first' },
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
  const context = await browser.newContext({ viewport: { width: 1100, height: 700 }, acceptDownloads: true })
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: site })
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
const saved = async (page, app = 'mycontacts', store = 'contacts') => {
  await page.evaluate(async ([app, store]) => {
    const records = window[app][store]
    for (let i = 0; i < 100 && (records.unsent || records.syncing); i++) {
      await records.syncNow()
      await new Promise((r) => setTimeout(r, 50))
    }
    if (records.unsent) throw new Error('changes were not sent')
  }, [app, store])
}
const sync = (page) => page.evaluate(() => window.mycontacts.contacts.syncNow())
const all = (page) => page.evaluate(() => window.mycontacts.contacts.contacts())
const titles = (page) => page.locator('.notes .title').allInnerTexts()
const field = (page, name) => page.locator(`form.edit [name=${name}]`)
const entry = (page, list, at = 0) => page.locator(`form.edit [data-name=${list}] .entry`).nth(at)
const save = (page) => page.getByRole('button', { name: 'Save', exact: true }).click()
const shot = async (page, name) => shots && page.screenshot({ path: join(shots, `contacts-${name}.png`) })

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
  await notes.page.keyboard.type('a note, not a contact')
  await saved(notes.page, 'mysync', 'notes')
  assert.equal(await notes.page.locator('nav.apps a', { hasText: 'Contacts' }).getAttribute('href'), '../contacts/')

  // The contacts sign in to the same account, and see no note.
  const a = await device('A', contactsOrigin)
  await shot(a.page, '1-sign-in')
  await signIn(a.page)
  await a.page.getByText('No contacts yet.').waitFor()
  assert.equal(await a.page.locator('nav.apps a[aria-current]').innerText(), 'Contacts')

  // A new contact; a birthday that is no day is refused in words.
  await a.page.getByRole('button', { name: 'New contact' }).first().click()
  await field(a.page, 'given').fill('Ada')
  await field(a.page, 'family').fill('Lovelace')
  await field(a.page, 'company').fill('Analytical Engines')
  await field(a.page, 'middle').fill('King')
  // No number and no email address are asked for until one is added.
  assert.equal(await a.page.locator('.many[data-name=phones] .entry, .many[data-name=emails] .entry').count(), 0)
  await a.page.getByRole('button', { name: 'Add phone number' }).click()
  await entry(a.page, 'phones').getByLabel('What this phone number is').fill('mobile')
  await entry(a.page, 'phones').getByLabel('Phone number', { exact: true }).fill('+41 79 123 45 67')
  await a.page.getByRole('button', { name: 'Add email address' }).click()
  await entry(a.page, 'emails').getByLabel('What this email address is').fill('work')
  await entry(a.page, 'emails').getByLabel('Email address', { exact: true }).fill('ada@example.org')
  await a.page.getByRole('button', { name: 'Add address' }).click()
  await entry(a.page, 'addresses').getByLabel('Street').fill('1 Main St\nFlat 2')
  await entry(a.page, 'addresses').getByLabel('Postcode').fill('W1')
  await entry(a.page, 'addresses').getByLabel('City').fill('London')
  await field(a.page, 'birthday').fill('10.12.1815')
  await save(a.page)
  await a.page.locator('form.edit .message', { hasText: 'a birthday is written 1990-05-17' }).waitFor()
  await shot(a.page, '2-edit')
  await field(a.page, 'birthday').fill('1815-12-10')
  await save(a.page)
  await a.page.locator('.contact h2', { hasText: 'Ada King Lovelace' }).waitFor()
  assert.deepEqual(await titles(a.page), ['Ada King Lovelace'])
  const shown = await a.page.locator('.contact .rows').innerText()
  for (const text of ['Analytical Engines', '+41 79 123 45 67', 'ada@example.org', '1 Main St\nFlat 2\nW1 London', '10 December 1815']) {
    assert.ok(shown.includes(text), `the contact shows ${text}`)
  }
  assert.equal(await a.page.locator('.row a', { hasText: '+41' }).getAttribute('href'), 'tel:+41791234567')
  await shot(a.page, '3-contact')
  await a.page.getByRole('button', { name: 'Copy number' }).click()
  await a.page.getByText('Number copied.').waitFor()
  assert.equal(await a.page.evaluate(() => navigator.clipboard.readText()), '+41 79 123 45 67')
  await saved(a.page)

  // The notes app, synced, still has one note and nothing else to show.
  await notes.page.evaluate(() => window.mysync.notes.syncNow())
  await eventually(async () => assert.equal(await notes.page.evaluate(() => window.mysync.notes.replica.contacts()).then((json) => JSON.parse(json).length), 1), 'the contact reaches the notes app’s replica')
  assert.equal(await notes.page.locator('.notes .title').count(), 1)

  // A second device adds a number while the first adds another: both are kept.
  const b = await device('B', contactsOrigin)
  await signIn(b.page)
  await b.page.locator('.notes .title', { hasText: 'Ada King Lovelace' }).click()
  await b.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await b.page.getByRole('button', { name: 'Add phone number' }).click()
  await entry(b.page, 'phones', 1).getByLabel('What this phone number is').fill('work')
  await entry(b.page, 'phones', 1).getByLabel('Phone number', { exact: true }).fill('044 555 00 00')
  await save(b.page)
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await a.page.getByRole('button', { name: 'Add phone number' }).click()
  await entry(a.page, 'phones', 1).getByLabel('What this phone number is').fill('home')
  await entry(a.page, 'phones', 1).getByLabel('Phone number', { exact: true }).fill('044 777 00 00')
  await save(a.page)
  await saved(b.page)
  await saved(a.page)
  await sync(b.page)
  for (const page of [a.page, b.page]) {
    await eventually(async () => assert.deepEqual((await all(page))[0].phones.map((phone) => phone.label).sort(), ['home', 'mobile', 'work']), 'both numbers are on both devices')
  }
  assert.deepEqual(await titles(a.page), ['Ada King Lovelace'])

  // The history says what changed, and gives an earlier version back.
  await a.page.getByRole('button', { name: 'History' }).click()
  await a.page.locator('.versions .what', { hasText: 'Changed: phone numbers' }).first().waitFor()
  await a.page.locator('.versions li', { hasText: 'Created' }).click()
  await shot(a.page, '4-history')
  await a.page.getByRole('button', { name: 'Restore this version' }).click()
  assert.equal((await all(a.page))[0].phones.length, 1)

  // Deleting puts it in the bin, from where it comes back.
  await a.page.getByRole('button', { name: 'Delete', exact: true }).click()
  await a.page.getByText('No contacts yet.').waitFor()
  await a.page.getByRole('button', { name: 'Bin (1)' }).click()
  await a.page.locator('.notes .title', { hasText: 'Ada King Lovelace' }).click()
  await a.page.getByRole('button', { name: 'Restore', exact: true }).click()
  assert.deepEqual(await titles(a.page), ['Ada King Lovelace'])

  // An address book's file comes in once, however often it is chosen.
  const vcf = 'BEGIN:VCARD\r\nVERSION:3.0\r\nN:Hopper;Grace;;;\r\nFN:Grace Hopper\r\nTEL;type=CELL:+1 555 0100\r\nitem1.EMAIL;type=INTERNET:grace@example.org\r\nitem1.X-ABLabel:Navy\r\nBDAY;X-APPLE-OMIT-YEAR=1604:1604-12-09\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nN:;;;;\r\nORG:Zeta Ltd;\r\nTEL;type=MAIN:0800 1\r\nEND:VCARD\r\n'
  const file = { name: 'contacts.vcf', mimeType: 'text/vcard', buffer: Buffer.from(vcf) }
  for (const expected of ['Import 2 contacts', 'Nothing new to import']) {
    await a.page.getByRole('button', { name: 'Settings' }).click()
    await a.page.getByLabel('File of contacts').setInputFiles(file)
    const go = a.page.getByRole('button', { name: expected })
    await go.waitFor()
    if (expected.startsWith('Import')) await a.page.getByText('1 contact has a photo; photos are not kept yet and will be left out.').waitFor()
    if (await go.isEnabled()) await go.click()
    else await a.page.getByRole('button', { name: 'Close' }).click()
  }
  assert.deepEqual(await titles(a.page), ['Ada King Lovelace', 'Grace Hopper', 'Zeta Ltd'])
  await a.page.getByLabel('Search contacts').fill('5550100')
  assert.deepEqual(await titles(a.page), ['Grace Hopper'])
  await a.page.locator('.notes .title', { hasText: 'Grace Hopper' }).click()
  const grace = await a.page.locator('.contact .rows').innerText()
  assert.ok(grace.includes('9 December') && !grace.includes('1604') && /navy email/i.test(grace), 'the imported contact reads well')
  await a.page.getByLabel('Search contacts').fill('nobody')
  await a.page.getByText('No contact matches.').waitFor()
  await a.page.getByLabel('Search contacts').fill('')

  // One contact is the user's own: it leads the list, here and on the other device.
  await a.page.locator('.notes .title', { hasText: 'Zeta Ltd' }).click()
  await a.page.getByRole('button', { name: 'This is me', exact: true }).click()
  await a.page.locator('.contact h2 .badge.me').waitFor()
  assert.deepEqual(await titles(a.page), ['Zeta LtdMe', 'Ada King Lovelace', 'Grace Hopper'])
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await titles(b.page))[0], 'Zeta LtdMe'), 'the other device has it on top too')
  await a.page.locator('.notes .title', { hasText: 'Grace Hopper' }).click()
  await a.page.getByRole('button', { name: 'This is me', exact: true }).click()
  assert.deepEqual(await titles(a.page), ['Grace HopperMe', 'Ada King Lovelace', 'Zeta Ltd'])
  await shot(a.page, '5-list')
  await a.page.getByRole('button', { name: 'This is not me', exact: true }).click()
  assert.deepEqual(await titles(a.page), ['Ada King Lovelace', 'Grace Hopper', 'Zeta Ltd'])

  // The export is a file other address books read.
  await a.page.getByRole('button', { name: 'Settings' }).click()
  const [download] = await Promise.all([a.page.waitForEvent('download'), a.page.getByRole('button', { name: 'Export…' }).click()])
  assert.match(download.suggestedFilename(), /^mycontacts-\d{4}-\d\d-\d\d\.vcf$/)
  const exported = readFileSync(await download.path(), 'utf8')
  assert.equal(exported.match(/BEGIN:VCARD/g).length, 3)
  assert.ok(exported.includes('N:Lovelace;Ada;King;;\r\n') && exported.includes('TEL;TYPE=CELL:+1 555 0100\r\n') && exported.includes('item1.X-ABLabel:Navy\r\n'), 'the export has the contacts')
  await saved(a.page)

  // With no connection the contacts still open and take a new one.
  await a.page.evaluate(() => navigator.serviceWorker.ready)
  await eventually(async () => assert.ok(await a.page.evaluate(() => !!navigator.serviceWorker.controller)), 'the copy of the app is ready')
  webDown = true
  await a.context.setOffline(true)
  await a.page.reload()
  await a.page.locator('.notes .title', { hasText: 'Ada King Lovelace' }).waitFor()
  await a.page.getByRole('button', { name: 'New contact' }).first().click()
  await field(a.page, 'given').fill('Made offline')
  await save(a.page)
  await a.page.locator('.status', { hasText: 'Offline — 1 change waiting' }).waitFor()
  webDown = false
  await a.context.setOffline(false)
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await all(b.page)).length, 4), 'everything reaches B')

  if (shots) {
    // On a phone: the list, then the contact alone, then the form.
    await a.page.setViewportSize({ width: 390, height: 760 })
    await a.page.getByRole('button', { name: 'Back to the list' }).click()
    await shot(a.page, '6-phone-list')
    await a.page.locator('.notes .title', { hasText: 'Ada King Lovelace' }).click()
    await shot(a.page, '7-phone-contact')
    await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
    await shot(a.page, '8-phone-edit')
    await a.page.getByRole('button', { name: 'Cancel' }).click()
  }

  // Installable: the page names a manifest, and the manifest an icon.
  const manifest = await (await fetch(`${contactsOrigin}manifest.webmanifest`)).json()
  assert.equal(manifest.name, 'mycontacts')
  assert.equal((await fetch(`${contactsOrigin}${manifest.icons[1].src}`)).status, 200)

  // The account page says when the contacts last synced, and signing out
  // there leaves nothing of the account's data in the browser.
  const leaving = await b.context.newPage()
  await leaving.goto(`${site}/account/`)
  await leaving.getByRole('button', { name: 'Sign out', exact: true }).waitFor()
  assert.ok((await leaving.locator('main.account').innerText()).includes('Contacts'), 'the account page knows the contacts')
  await leaving.getByRole('button', { name: 'Sign out', exact: true }).click()
  await leaving.close()
  await b.page.getByRole('button', { name: 'Sign in' }).waitFor()
  await eventually(async () => assert.deepEqual(await b.page.evaluate(async () => [(await indexedDB.databases()).length, Object.keys(JSON.parse(localStorage.getItem('mysync.session'))).sort()]), [0, ['server', 'username']]), 'nothing of the account is left')

  console.log('contacts e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  for (const web of webs) web.close()
  rmSync(dir, { recursive: true, force: true })
}
