// End-to-end test of the password vault: the notes app and the vault as two
// folders of one site, and a real server on an origin of its own, as in
// production.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/vault-e2e.mjs
//
// Set SHOTS to a folder to keep screenshots.
import { spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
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
const vaultOrigin = `${site}/vault/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-vault-e2e-'))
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
// The code an authenticator shows for the key "12345678901234567890" (RFC 6238).
const KEY = 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ'
const codeAt = (ms) => {
  const counter = Buffer.alloc(8)
  counter.writeBigUInt64BE(BigInt(Math.floor(ms / 30000)))
  const hash = createHmac('sha1', '12345678901234567890').update(counter).digest()
  return String((hash.readUInt32BE(hash[19] & 15) & 0x7fffffff) % 1e6).padStart(6, '0')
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
const saved = async (page, app = 'myvault', store = 'vault') => {
  await page.evaluate(async ([app, store]) => {
    const records = window[app][store]
    for (let i = 0; i < 100 && (records.unsent || records.syncing); i++) {
      await records.syncNow()
      await new Promise((r) => setTimeout(r, 50))
    }
    if (records.unsent) throw new Error('changes were not sent')
  }, [app, store])
}
const sync = (page) => page.evaluate(() => window.myvault.vault.syncNow())
const logins = (page) => page.evaluate(() => window.myvault.vault.logins())
const titles = (page) => page.locator('.notes .title').allInnerTexts()
const field = (page, name) => page.locator(`form.edit [name=${name}]`)
const shot = async (page, name) => shots && page.screenshot({ path: join(shots, `vault-${name}.png`) })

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
  await notes.page.keyboard.type('a note, not a login')
  await saved(notes.page, 'mysync', 'notes')

  // The vault signs in to the same account, and sees no note.
  const a = await device('A', vaultOrigin)
  await shot(a.page, '1-sign-in')
  await signIn(a.page)
  await a.page.getByText('No logins yet.').waitFor()
  // The password is not kept; the sign-in is the site's, as the notes app keeps it.
  const kept = await a.page.evaluate(() => JSON.stringify({ ...localStorage, ...sessionStorage }))
  assert.ok(!kept.includes(password) && !kept.includes('myvault.locked'), 'the password is not kept')

  // A new login, with a made-up password and a key for one-time codes.
  await a.page.getByRole('button', { name: 'New login' }).first().click()
  await field(a.page, 'name').fill('Bank')
  await field(a.page, 'username').fill('ann')
  await field(a.page, 'email').fill('ann@bank.example')
  await field(a.page, 'phone').fill('+41 79 000 00 00')
  await a.page.getByRole('button', { name: 'Make one up' }).click()
  const made = await field(a.page, 'password').inputValue()
  assert.equal(made.length, 20)
  await field(a.page, 'url').fill('www.bank.example/login')
  await field(a.page, 'totp').fill('not a key!')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('form.edit .message', { hasText: 'The key for one-time codes cannot be read' }).waitFor()
  await shot(a.page, '2-edit')
  await field(a.page, 'totp').fill(KEY)
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('.login h2', { hasText: 'Bank' }).waitFor()
  assert.deepEqual(await titles(a.page), ['Bank'])
  // The email and the phone the account goes by are shown beside the username, each to copy.
  const lines = await a.page.locator('.login').innerText()
  assert.ok(lines.includes('ann@bank.example') && lines.includes('+41 79 000 00 00'))
  for (const what of ['username', 'email', 'phone']) await a.page.getByRole('button', { name: `Copy ${what}` }).waitFor()
  // The password is not shown until asked for; the code is the authenticator's.
  assert.ok(!(await a.page.locator('.login').innerText()).includes(made))
  const shown = (await a.page.locator('.value.code').innerText()).replace(' ', '')
  assert.ok([codeAt(Date.now()), codeAt(Date.now() - 30000)].includes(shown), `the code ${shown} is the one for now`)
  await a.page.getByRole('button', { name: 'Show', exact: true }).click()
  assert.ok((await a.page.locator('.login').innerText()).includes(made))
  assert.equal(await a.page.locator('.row a').getAttribute('href'), 'https://www.bank.example/login')
  await shot(a.page, '3-login')
  await a.page.getByRole('button', { name: 'Copy password' }).click()
  await a.page.getByText('Password copied. It is cleared from the clipboard in 30 seconds while this page stays open.').waitFor()
  const passwordCopied = Date.now()
  const clipboard = (page) => page.evaluate(() => navigator.clipboard.readText())
  assert.equal(await clipboard(a.page), made)
  await saved(a.page)

  // The notes app, synced, still has one note and nothing else to show.
  await notes.page.evaluate(() => window.mysync.notes.syncNow())
  await eventually(async () => assert.equal(await notes.page.evaluate(() => window.mysync.notes.replica.logins()).then((json) => JSON.parse(json).length), 1), 'the login reaches the notes app’s replica')
  assert.equal(await notes.page.evaluate(() => window.mysync.notes.list().length), 1)
  assert.equal(await notes.page.locator('.notes .title').count(), 1)
  assert.equal(await a.page.evaluate(() => JSON.parse(window.myvault.vault.replica.notes()).length), 1, 'the note is in the vault’s replica too, unseen')

  // Half a minute after it was copied the password is off the clipboard, and not before.
  while (await clipboard(a.page) !== '') {
    assert.ok(Date.now() - passwordCopied < 40000, 'a copied password is taken off the clipboard after half a minute')
    await a.page.waitForTimeout(500)
  }
  assert.ok(Date.now() - passwordCopied >= 29000, 'a copied password stays for half a minute')
  // Something ordinary copied after a password is not taken off in the password's place.
  await a.page.getByRole('button', { name: 'Copy password' }).click()
  await a.page.getByText('Password copied.').waitFor()
  await a.page.getByRole('button', { name: 'Copy username' }).click()
  await a.page.getByText('Username copied.').waitFor()
  const username = await clipboard(a.page)
  assert.ok(username && username !== made)
  // A browser that does not let a page clear the clipboard: said, not passed over.
  await a.page.evaluate(() => {
    window.realWriteText = navigator.clipboard.writeText.bind(navigator.clipboard)
    navigator.clipboard.writeText = (text) => text === '' ? Promise.reject(new Error('not allowed')) : window.realWriteText(text)
  })
  await a.page.getByRole('button', { name: 'Copy password' }).click()
  await a.page.getByText('Password copied.').waitFor()
  // Signing out, the vault clears what it can before it lets go; here it cannot.
  await a.page.evaluate(() => window.myvault.clearClipboard())
  await a.page.getByText('The clipboard could not be cleared in this browser. Copy something else to replace what was copied.').waitFor()
  await a.page.evaluate(() => { navigator.clipboard.writeText = window.realWriteText })
  await a.page.getByRole('button', { name: 'Copy username' }).click()
  await a.page.getByText('Username copied.').waitFor()

  // Opened again, the vault is there with no password asked.
  await a.page.reload()
  await a.page.locator('.notes .title', { hasText: 'Bank' }).waitFor()
  assert.equal(await clipboard(a.page), username, 'what was copied after a password is left alone, also on leaving')
  await shot(a.page, '4-reopened')

  // A second device gets the login and changes its password; the first has the history.
  const b = await device('B', vaultOrigin)
  await signIn(b.page)
  await b.page.locator('.notes .title', { hasText: 'Bank' }).click()
  await b.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await field(b.page, 'password').fill('changed on B')
  await b.page.getByRole('button', { name: 'Save', exact: true }).click()
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.equal((await logins(a.page))[0].password, 'changed on B'), 'the change reaches A')
  await a.page.locator('.notes .title', { hasText: 'Bank' }).click()
  await a.page.getByRole('button', { name: 'History' }).click()
  await a.page.locator('.versions .what', { hasText: 'Changed: password' }).waitFor()
  await a.page.locator('.versions li', { hasText: 'Created' }).click()
  await shot(a.page, '5-history')
  await a.page.getByRole('button', { name: 'Restore this version' }).click()
  assert.equal((await logins(a.page))[0].password, made)

  // Deleting puts it in the bin, from where it comes back.
  await a.page.getByRole('button', { name: 'Delete', exact: true }).click()
  await a.page.getByText('No logins yet.').waitFor()
  await a.page.getByRole('button', { name: 'Bin (1)' }).click()
  await a.page.locator('.notes .title', { hasText: 'Bank' }).click()
  await a.page.getByRole('button', { name: 'Restore', exact: true }).click()
  assert.deepEqual(await titles(a.page), ['Bank'])

  // Another password manager's file comes in once, however often it is chosen.
  const file = { name: 'passwords.csv', mimeType: 'text/csv', buffer: Buffer.from('name,url,username,password,note\nShop,https://shop.example,ann,"p,w",\nMail,mail.example,ann@mail.example,secret,two\n') }
  for (const expected of ['Import 2 logins', 'Nothing new to import']) {
    await a.page.getByRole('button', { name: 'Settings' }).click()
    await a.page.getByLabel('File of logins').setInputFiles(file)
    const go = a.page.getByRole('button', { name: expected })
    await go.waitFor()
    if (await go.isEnabled()) await go.click()
    else await a.page.getByRole('button', { name: 'Close' }).click()
  }
  assert.deepEqual(await titles(a.page), ['Bank', 'Mail', 'Shop'])
  await a.page.getByLabel('Search logins').fill('shop')
  assert.deepEqual(await titles(a.page), ['Shop'])
  await a.page.getByLabel('Search logins').fill('secret')
  await a.page.getByText('No login matches.').waitFor()
  await a.page.getByLabel('Search logins').fill('')
  await shot(a.page, '6-list')

  // The export is a file other password managers read.
  await a.page.getByRole('button', { name: 'Settings' }).click()
  const [download] = await Promise.all([a.page.waitForEvent('download'), a.page.getByRole('button', { name: 'Export…' }).click()])
  const exported = readFileSync(await download.path(), 'utf8')
  assert.ok(exported.startsWith('folder,favorite,type,name,') && exported.includes(`www.bank.example/login,ann,${made.includes(',') || made.includes('"') ? '"' : ''}`) && exported.includes('"p,w"'), 'the export has the logins')
  await saved(a.page)

  // With no connection the vault still opens and takes a new login.
  await a.page.evaluate(() => navigator.serviceWorker.ready)
  await eventually(async () => assert.ok(await a.page.evaluate(() => !!navigator.serviceWorker.controller)), 'the copy of the app is ready')
  webDown = true
  await a.context.setOffline(true)
  await a.page.reload()
  await a.page.locator('.notes .title', { hasText: 'Bank' }).waitFor()
  await a.page.getByRole('button', { name: 'New login' }).first().click()
  await field(a.page, 'name').fill('Made offline')
  await field(a.page, 'password').fill('x')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('.status', { hasText: 'Offline — 1 change waiting' }).waitFor()

  assert.deepEqual(await titles(a.page), ['Bank', 'Made offline', 'Mail', 'Shop'])
  webDown = false
  await a.context.setOffline(false)
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await logins(b.page)).length, 4), 'everything reaches B')

  // The reports: nothing to say at first, then a login saved twice whose
  // password another login has too. The report leads to the login.
  const duplicates = b.page.locator('.sidebar .reports button', { hasText: 'Duplicates' })
  assert.equal(await duplicates.getAttribute('title'), 'No duplicates found.')
  assert.equal(await duplicates.locator('.badge').count(), 0)
  await b.page.evaluate(() => window.myvault.vault.saveLogin(null, { name: 'Shop again', username: 'Ann', password: 'x', url: 'https://www.shop.example/account', totp: '', notes: '' }))
  await duplicates.locator('.badge', { hasText: '2' }).waitFor()
  await duplicates.click()
  await b.page.locator('.report', { hasText: '1 login saved more than once, 1 password used by more than one login.' }).waitFor()
  assert.deepEqual(await b.page.locator('.report .found > strong').allInnerTexts(), ['shop.example · ann', 'One password, 2 logins'])
  assert.ok(!(await b.page.locator('.pane').innerText()).includes('p,w'), 'a report shows no password')
  assert.equal(await b.page.getByRole('button', { name: 'Edit', exact: true }).isVisible(), false)
  await shot(b.page, '9-report')
  await b.page.locator('.report .found .title', { hasText: 'Shop again' }).first().click()
  await b.page.locator('.login h2', { hasText: 'Shop again' }).waitFor()
  assert.equal(await b.page.locator('.report').count(), 0)

  // The weak passwords: each with its score and why, the weakest first, and
  // nothing of the password itself.
  const weak = b.page.locator('.sidebar .reports button', { hasText: 'Weak passwords' })
  const weakBefore = Number(await weak.locator('.badge').innerText())
  await b.page.evaluate(() => window.myvault.vault.saveLogin(null, { name: 'Old forum', username: 'ann', password: 'Summer2024!', url: 'https://forum.example', totp: 'JBSWY3DPEHPK3PXP', notes: '' }))
  await b.page.evaluate(() => window.myvault.vault.saveLogin(null, { name: 'Short login', username: 'ann', password: 'vR7#kq2Lw9!', url: 'https://short.example', totp: '', notes: '' }))
  await weak.locator('.badge', { hasText: String(weakBefore + 2) }).waitFor()
  await weak.click()
  await b.page.locator('.report', { hasText: `${weakBefore + 2} weak passwords.` }).waitFor()
  const forum = b.page.locator('.report .found', { hasText: 'Old forum' })
  assert.equal(await forum.locator('> strong').innerText(), 'Fair · score 2 of 4')
  assert.match(await forum.locator('.hint').innerText(), /^A common password plus a few more characters\./)
  const scores = (await b.page.locator('.report .found > strong').allInnerTexts()).map((title) => Number(title.match(/score (\d) of 4/)[1]))
  assert.deepEqual(scores, [...scores].sort(), 'the weakest first')
  const short = b.page.locator('.report .found', { hasText: 'Short login' })
  assert.match(await short.locator('> strong').innerText(), /^Too short · score [34] of 4$/)
  assert.match(await short.locator('.hint').innerText(), /at least 12 characters/)
  assert.ok(!(await b.page.locator('.pane').innerText()).includes('Summer'), 'a report shows no password')
  await shot(b.page, '9-weak')
  await forum.locator('.title').click()
  await b.page.locator('.login h2', { hasText: 'Old forum' }).waitFor()
  await b.page.evaluate(() => {
    const { vault } = window.myvault
    for (const name of ['Old forum', 'Short login']) vault.trashLogin(vault.logins().find((login) => login.name === name).id)
  })
  await saved(b.page)

  // Bitwarden's own file brings its cards, identities and notes; what a card hides stays hidden until asked for.
  const bitwarden = { name: 'bitwarden.json', mimeType: 'application/json', buffer: Buffer.from(JSON.stringify({ encrypted: false, items: [
    { type: 3, name: 'Everyday card', notes: 'limit 500', card: { cardholderName: 'Ann Lee', brand: 'Visa', number: '4111111111111111', expMonth: '4', expYear: '2030', code: '123' } },
    { type: 4, name: 'Me', identity: { firstName: 'Ann', lastName: 'Lee', email: 'ann@example.org', city: 'Bern', ssn: '756.1234' } },
    { type: 2, name: 'Alarm', notes: 'The code is 4711', secureNote: { type: 0 } },
    { type: 6, name: 'Something newer', passkey: {} },
  ] })) }
  await b.page.getByRole('button', { name: 'Settings' }).click()
  await b.page.getByLabel('File of logins').setInputFiles(bitwarden)
  await b.page.getByText('1 card, 1 identity, 1 note in this file.').waitFor()
  await b.page.getByText('1 entry is of a kind the vault does not keep').waitFor()
  await b.page.getByRole('button', { name: 'Import 3 items' }).click()
  await b.page.getByText('3 items imported.').waitFor()
  await b.page.locator('.notes li', { hasText: 'Visa •••• 1111' }).getByRole('button').click()
  await b.page.locator('.login h2', { hasText: 'Everyday card' }).waitFor()
  assert.deepEqual(await b.page.locator('.row .label').allInnerTexts().then((labels) => labels.map((label) => label.toLowerCase())), ['cardholder', 'brand', 'number', 'expiry month', 'expiry year', 'security code', 'notes'])
  assert.ok(!(await b.page.locator('.login').innerText()).includes('4111111111111111'))
  await b.page.getByRole('button', { name: 'Show number' }).click()
  assert.ok((await b.page.locator('.login').innerText()).includes('4111111111111111'))
  await shot(b.page, '10-card')
  // An identity has one name; what the file has and the vault has no line for is in its notes.
  await b.page.locator('.notes li', { hasText: 'Ann Lee' }).getByRole('button').click()
  await b.page.locator('.login h2', { hasText: 'Me' }).waitFor()
  assert.deepEqual(await b.page.locator('.row .label').allInnerTexts().then((labels) => labels.map((label) => label.toLowerCase())), ['full name', 'social security number', 'notes'])
  assert.ok((await b.page.locator('.login').innerText()).includes('Email: ann@example.org\nCity: Bern'))
  await b.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await field(b.page, 'passportIssued').fill('2021-05-01')
  await field(b.page, 'passportExpires').fill('2031-04-30')
  await field(b.page, 'taxId').fill('CHE-123.456.789')
  if (shots) {
    // The whole form, without the toast of the import over it.
    const size = b.page.viewportSize()
    await b.page.setViewportSize({ width: size.width, height: 1000 })
    await b.page.locator('.toast').waitFor({ state: 'hidden' }).catch(() => {})
    await shot(b.page, '10-identity')
    await b.page.setViewportSize(size)
  }
  await b.page.getByRole('button', { name: 'Save' }).click()
  await b.page.locator('.row .value', { hasText: '2031-04-30' }).waitFor()
  await saved(b.page)
  // The types in the sidebar: how many there are of each, and each narrows the list to its own.
  const type = (name) => b.page.locator('.sidebar .types button', { hasText: name })
  assert.deepEqual(await b.page.locator('.sidebar .types button').allInnerTexts().then((rows) => rows.map((row) => row.replace(/\s+/g, ' '))), ['All items 8', 'Logins 5', 'Cards 1', 'Identities 1', 'Notes 1'])
  await type('Cards').click()
  assert.deepEqual(await titles(b.page), ['Everyday card'])
  assert.equal(await type('Cards').getAttribute('aria-pressed'), 'true')
  await shot(b.page, '10-types')
  await type('Logins').click()
  assert.equal((await titles(b.page)).length, 5)
  await b.page.getByLabel('Search logins').fill('alarm')
  await b.page.getByText('No login matches.').waitFor()
  await type('Notes').click()
  assert.deepEqual(await titles(b.page), ['Alarm'])
  await b.page.getByLabel('Search logins').fill('')
  await type('All items').click()
  assert.equal((await titles(b.page)).length, 8)
  // A passkey comes with Bitwarden's file too. Here it is shown, renamed and deleted; its key is in nothing the page is given.
  const passkeys = { name: 'passkeys.json', mimeType: 'application/json', buffer: Buffer.from(JSON.stringify({ encrypted: false, items: [
    { type: 1, name: 'Key site', login: { uris: [{ uri: 'https://keys.example' }], username: 'ann', password: 'pw-keys', fido2Credentials: [{
      credentialId: '00112233-4455-6677-8899-aabbccddeeff', keyType: 'public-key', keyAlgorithm: 'ECDSA', keyCurve: 'P-256',
      keyValue: 'MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwehRANCAAQeGFMv1HVMAvMEHZx1zrM7g__YGsfOT-iCzLHJi8WJbqRsMRxOL_QN2Wo2U-bkVEXTLf5Ibs7XXHqQxqGIgcCj',
      rpId: 'keys.example', userHandle: 'dXNlci0x', userName: 'ann@keys.example', counter: '0', discoverable: 'true',
    }] } },
  ] })) }
  await b.page.getByRole('button', { name: 'Settings' }).click()
  await b.page.getByLabel('File of logins').setInputFiles(passkeys)
  await b.page.getByText('1 login, 1 passkey in this file.').waitFor()
  await b.page.getByRole('button', { name: 'Import 2 items' }).click()
  await b.page.getByText('2 items imported.').waitFor()
  await b.page.locator('.notes li', { hasText: 'Passkey · ann@keys.example' }).getByRole('button').click()
  await b.page.locator('.login h2', { hasText: 'Key site' }).waitFor()
  assert.deepEqual(await b.page.locator('.row .label').allInnerTexts().then((labels) => labels.map((label) => label.toLowerCase())), ['passkey', 'username', 'website'])
  const passkey = (await logins(b.page)).find((login) => login.kind === 'passkey')
  assert.deepEqual([passkey.username, passkey.host, passkey.password], ['ann@keys.example', 'keys.example', ''])
  assert.ok(!JSON.stringify(passkey).includes('MIGH'))
  await shot(b.page, '10-passkey')
  // Its form has a name and notes, and nothing that would make it something else.
  await b.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await b.page.locator('form.edit h2', { hasText: 'Edit passkey' }).waitFor()
  assert.equal(await field(b.page, 'password').count() + await field(b.page, 'kind').count() + await field(b.page, 'username').count(), 0)
  await field(b.page, 'name').fill('Key site passkey')
  await b.page.getByRole('button', { name: 'Save' }).click()
  await b.page.locator('.login h2', { hasText: 'Key site passkey' }).waitFor()
  assert.equal((await logins(b.page)).find((login) => login.id === passkey.id).kind, 'passkey')
  // Nobody adds one by hand.
  await b.page.getByRole('button', { name: 'New login' }).first().click()
  assert.deepEqual(await field(b.page, 'kind').locator('option').allInnerTexts(), ['Login', 'Card', 'Identity', 'Note', 'SSH key'])
  await b.page.getByRole('button', { name: 'Cancel' }).click()
  // Deleted, it is in the bin like anything else; its login stays.
  await b.page.locator('.notes li', { hasText: 'Key site passkey' }).getByRole('button').click()
  await b.page.getByRole('button', { name: 'Delete', exact: true }).click()
  await b.page.getByText('“Key site passkey” is in the bin.').waitFor()
  assert.deepEqual((await logins(b.page)).filter((login) => login.host === 'keys.example').map((login) => login.kind), ['login'])
  await b.page.locator('.notes li', { hasText: 'Everyday card' }).getByRole('button').click()
  await b.page.locator('.login h2', { hasText: 'Everyday card' }).waitFor()

  // A card is changed in a form of its own lines.
  await b.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await b.page.locator('form.edit h2', { hasText: 'Edit card' }).waitFor()
  assert.equal(await field(b.page, 'password').count() + await field(b.page, 'kind').count(), 0)
  await field(b.page, 'code').fill('456')
  await b.page.getByRole('button', { name: 'Save' }).click()
  await b.page.locator('.login h2', { hasText: 'Everyday card' }).waitFor()
  assert.equal((await logins(b.page)).find((login) => login.kind === 'card').details.find((detail) => detail.key === 'code').value, '456')
  // A new entry says what it is in the form; what was typed stays when that changes.
  await b.page.getByRole('button', { name: 'New login' }).first().click()
  await field(b.page, 'name').fill('Spare key')
  await field(b.page, 'kind').selectOption('identity')
  await field(b.page, 'fullName').waitFor()
  assert.deepEqual(await b.page.locator('form.edit input[type=text]').evaluateAll((inputs) => inputs.map((input) => input.name)), ['name', 'fullName', 'ssn', 'passportNumber', 'passportIssued', 'passportExpires', 'taxRegistryNumber', 'taxId'])
  await field(b.page, 'kind').selectOption('note')
  await b.page.locator('form.edit h2', { hasText: 'New note' }).waitFor()
  assert.equal(await field(b.page, 'name').inputValue(), 'Spare key')
  assert.equal(await field(b.page, 'username').count() + await field(b.page, 'fullName').count(), 0)
  await field(b.page, 'notes').fill('Under the third flowerpot')
  await b.page.getByRole('button', { name: 'Save' }).click()
  await b.page.locator('.row .value', { hasText: 'Under the third flowerpot' }).waitFor()
  assert.deepEqual((await logins(b.page)).map((login) => login.kind).sort(), ['card', 'identity', 'login', 'login', 'login', 'login', 'login', 'login', 'note', 'note'])
  // An SSH key: the pair is made in the form, the private key stays hidden
  // until asked for, and its server is one press away.
  await b.page.getByRole('button', { name: 'New login' }).first().click()
  await field(b.page, 'kind').selectOption('ssh')
  await b.page.locator('form.edit h2', { hasText: 'New SSH key' }).waitFor()
  await field(b.page, 'host').fill('example.org')
  await field(b.page, 'port').fill('2222')
  await field(b.page, 'sshUsername').fill('ann')
  await b.page.getByRole('button', { name: 'Make a new key pair' }).click()
  const publicKey = await field(b.page, 'publicKey').inputValue()
  assert.match(publicKey, /^ssh-ed25519 \S+ ann@example\.org$/)
  assert.match(await field(b.page, 'privateKey').inputValue(), /^-----BEGIN OPENSSH PRIVATE KEY-----\n[\s\S]+\n-----END OPENSSH PRIVATE KEY-----\n$/)
  // A key that is pasted alone gets its public key when it is saved.
  await field(b.page, 'publicKey').fill('')
  await b.page.getByRole('button', { name: 'Save' }).click()
  await b.page.locator('.login h2', { hasText: 'example.org' }).waitFor()
  assert.deepEqual(await b.page.locator('.row .label').allInnerTexts().then((labels) => labels.map((label) => label.toLowerCase())), ['connect', 'host', 'port', 'username', 'public key', 'private key'])
  assert.equal(await b.page.locator('.row .value', { hasText: 'ssh-ed25519' }).innerText(), publicKey)
  assert.ok(!(await b.page.locator('.login').innerText()).includes('OPENSSH'))
  await b.page.getByRole('button', { name: 'Show private key' }).click()
  assert.ok((await b.page.locator('.login').innerText()).includes('BEGIN OPENSSH PRIVATE KEY'))
  await b.page.getByRole('button', { name: 'Show private key' }).click()
  assert.equal(await b.page.getByRole('link', { name: 'Connect' }).getAttribute('href'), 'ssh://ann@example.org:2222')
  await b.page.getByRole('button', { name: 'Copy command' }).click()
  await b.page.getByText('Command copied.').waitFor()
  assert.equal(await b.page.evaluate(() => navigator.clipboard.readText()), 'ssh -p 2222 ann@example.org')
  assert.equal(await b.page.locator('.notes li', { hasText: 'ann@example.org' }).count(), 1)
  await shot(b.page, '11-ssh')
  // A key file that is chosen fills the form the same way.
  await b.page.getByRole('button', { name: 'Edit', exact: true }).click()
  const keyOnFile = await field(b.page, 'privateKey').inputValue()
  await field(b.page, 'privateKey').fill('')
  await b.page.getByLabel('Private key file').setInputFiles({ name: 'id_ed25519.pub', mimeType: 'text/plain', buffer: Buffer.from(publicKey) })
  await b.page.getByText('This is a public key.').waitFor()
  await b.page.getByLabel('Private key file').setInputFiles({ name: 'id_ed25519', mimeType: 'application/octet-stream', buffer: Buffer.from(keyOnFile) })
  await eventually(async () => assert.equal(await field(b.page, 'privateKey').inputValue(), keyOnFile), 'the key file is in the form')
  assert.equal(await field(b.page, 'publicKey').inputValue(), '')
  await b.page.getByRole('button', { name: 'Save' }).click()
  await b.page.locator('.row .value', { hasText: 'ssh-ed25519' }).waitFor()
  assert.equal((await logins(b.page)).find((login) => login.kind === 'ssh').details.find((detail) => detail.key === 'publicKey').value, publicKey)
  // Only logins are in the reports.
  assert.equal(await duplicates.locator('.badge').innerText(), '2')
  await saved(b.page)

  if (shots) {
    // On a phone: the list, then the login alone.
    await a.page.setViewportSize({ width: 390, height: 760 })
    await shot(a.page, '7-phone-list')
    await a.page.locator('.notes .title', { hasText: 'Bank' }).click()
    await shot(a.page, '8-phone-login')
  }

  // Installable: the page names a manifest, and the manifest an icon.
  const manifest = await (await fetch(`${vaultOrigin}manifest.webmanifest`)).json()
  assert.equal(manifest.name, 'myvault')
  assert.equal((await fetch(`${vaultOrigin}${manifest.icons[1].src}`)).status, 200)

  // An open tab notices that a newer version of the vault is out.
  await b.page.route('**/version.json', (route) => route.fulfill({ json: { build: 'main-NEWER.js style-NEWER.css' } }))
  await b.page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
  await b.page.getByText('A new version of myvault is ready.').waitFor()
  await b.page.unroute('**/version.json')
  await b.page.getByRole('button', { name: 'Reload' }).click()
  await b.page.locator('.sidebar').waitFor()
  assert.equal(await b.page.evaluate(() => navigator.clipboard.readText()), 'ssh -p 2222 ann@example.org', 'leaving the vault does not clear an ordinary copy')
  assert.equal(await b.page.locator('.update').isVisible(), false)

  // Signing out leaves nothing of the account's data in the browser.
  const leaving = await b.context.newPage()
  await leaving.goto(`${site}/account/`)
  await leaving.getByRole('button', { name: 'Sign out', exact: true }).click()
  await leaving.close()
  await b.page.getByRole('button', { name: 'Sign in' }).waitFor()
  await eventually(async () => assert.deepEqual(await b.page.evaluate(async () => [(await indexedDB.databases()).length, Object.keys(JSON.parse(localStorage.getItem('mysync.session'))).sort()]), [0, ['server', 'username']]), 'nothing of the account is left')

  console.log('vault e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  for (const web of webs) web.close()
  rmSync(dir, { recursive: true, force: true })
}
