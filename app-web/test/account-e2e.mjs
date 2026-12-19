// End-to-end test of the account page and of the apps as one site with one
// sign-in: notes/, vault/ and account/ side by side, with a real server on an origin of its
// own, as in production.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/account-e2e.mjs
//
// Set SHOTS to a folder to keep screenshots.
import { spawn } from 'node:child_process'
import { createHmac } from 'node:crypto'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { extname, join, normalize } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'
import { chromium } from 'playwright'

const root = fileURLToPath(new URL('../..', import.meta.url))
const port = 19000 + Math.floor(Math.random() * 900)
const api = `http://127.0.0.1:${port}`
const site = `http://localhost:${port + 2000}`
const vaultPage = `${site}/vault/`
const accountPage = `${site}/account/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-account-e2e-'))
const shots = process.env.SHOTS
const binary = process.env.MYSYNC_BIN || join(root, 'target/debug/mysync')

const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm', '.svg': 'image/svg+xml', '.png': 'image/png', '.webmanifest': 'application/manifest+json' }
const serve = (folder, origin) =>
  createServer((request, response) => {
    const path = normalize(new URL(request.url, origin).pathname.replace(/\/$/, '/index.html'))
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
const first = 'correct horse battery'
const second = 'staple gun and a ladder'
let shot = 0
const picture = async (page, name, fullPage = false) => shots && page.screenshot({ path: join(shots, `account-${String(++shot).padStart(2, '0')}-${name}.png`), fullPage })

async function open(name, url, userAgent) {
  const context = await browser.newContext({ viewport: { width: 1000, height: 700 }, deviceScaleFactor: shots ? 2 : 1, userAgent })
  const page = await context.newPage()
  page.on('pageerror', (error) => { throw new Error(`${name}: ${error.message}`) })
  page.on('console', (m) => m.type() === 'error' && !/Failed to load resource/.test(m.text()) && console.error(`${name} console:`, m.text()))
  await page.goto(url)
  return page
}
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
const fill = async (page, password, username = 'davide') => {
  await page.getByLabel('Server').fill(api)
  await page.getByLabel('Username').fill(username)
  await page.getByLabel('Password', { exact: true }).fill(password)
}
const codeAt = (secret, step) => {
  const counter = Buffer.alloc(8)
  counter.writeBigUInt64BE(BigInt(step))
  const digest = createHmac('sha1', secret).update(counter).digest()
  return String((digest.readUInt32BE(digest[19] & 15) & 0x7fffffff) % 1000000).padStart(6, '0')
}

try {
  // An account is made on the account page, which signs the whole site in.
  const account = await open('account', accountPage)
  await account.getByLabel('Server').fill(api)
  await account.getByLabel('Server').blur()
  await account.getByRole('button', { name: 'Create an account' }).click()
  await picture(account, 'create')
  await fill(account, first)
  await account.getByLabel('Repeat password').fill('something else')
  await account.getByRole('button', { name: 'Create account' }).click()
  await account.getByText('The two passwords are not the same.').waitFor()
  await account.getByLabel('Repeat password').fill(first)
  await account.getByRole('button', { name: 'Create account' }).click()
  await account.getByText('Signed in as davide').waitFor()
  await account.getByText('Off: signing in asks for your password only.').waitFor()
  // Nothing is kept on the server yet, and the page says so.
  await account.getByText(/^0 items: your notes, passwords, tasks and contacts together/).waitFor()
  await picture(account, 'signed-in')
  await account.reload()
  await account.getByText('Signed in as davide').waitFor()

  // The vault and the notes, in the same browser, open with no sign-in of
  // their own, each with its own records and its own tab.
  const context = account.context()
  const other = async (name, url) => {
    const page = await context.newPage()
    page.on('pageerror', (error) => { throw new Error(`${name}: ${error.message}`) })
    await page.goto(url)
    return page
  }
  const vault = await other('vault', vaultPage)
  await vault.locator('.sidebar').waitFor()
  assert.equal(await vault.locator('nav.apps a[aria-current]').innerText(), 'Passwords')
  // The apps' settings have nothing of the account but the way to its page.
  await vault.getByRole('button', { name: 'Settings' }).click()
  assert.equal(await vault.getByRole('link', { name: 'Open the account page' }).getAttribute('href'), await vault.locator('nav.apps').getByRole('link', { name: 'Account' }).getAttribute('href'))
  assert.equal(await vault.getByText('Change password').count(), 0)
  await vault.getByRole('button', { name: 'Close' }).click()
  await picture(vault, 'vault-menu')
  // The address alone leads to the account page; the menu leads on to the notes.
  const notes = await other('notes', site)
  await notes.waitForURL(accountPage)
  await notes.getByText('Signed in as davide').waitFor()
  await notes.locator('nav.apps').getByRole('link', { name: 'Notes' }).click()
  await notes.waitForURL(`${site}/notes/`)
  await notes.locator('.sidebar').waitFor()
  assert.equal(await notes.locator('nav.apps a[aria-current]').innerText(), 'Notes')
  const databases = () => account.evaluate(async () => (await indexedDB.databases()).map(({ name }) => name.split(':')[0]).sort())
  assert.deepEqual(await databases(), ['mysync', 'myvault'])
  await new Promise((r) => setTimeout(r, 500))
  assert.equal(await vault.locator('.sidebar').isVisible(), true, 'the notes did not take the vault\'s tab')

  // The account page says when each app last synced in this browser, as each does.
  await account.locator('.synced', { hasText: /Notes: synced at \d/ }).waitFor()
  await account.locator('.synced', { hasText: /Passwords: synced at \d/ }).waitFor()
  assert.match(await account.locator('.synced').innerText(), /Tasks: not synced yet/)
  await picture(account, 'last-synced')

  // System follows each device live. Explicit choices reach open tabs,
  // survive signing back in and sync to a browser without any local cache.
  const theme = account.getByLabel('Theme', { exact: true })
  const scheme = (page, expected) => page.waitForFunction((value) => {
    const style = getComputedStyle(document.documentElement)
    const background = value === 'dark' ? '#171a18' : '#fbfaf7'
    return style.colorScheme === value && style.getPropertyValue('--bg').trim() === background &&
      document.querySelector('meta[name="theme-color"]').content === background
  }, expected)
  assert.equal(await theme.inputValue(), 'system')
  await notes.emulateMedia({ colorScheme: 'dark' })
  await scheme(notes, 'dark')
  await notes.emulateMedia({ colorScheme: 'light' })
  await scheme(notes, 'light')
  await vault.emulateMedia({ colorScheme: 'dark' })
  await theme.selectOption('light')
  await scheme(vault, 'light')
  await theme.selectOption('system')
  await scheme(vault, 'dark')
  await scheme(notes, 'light')
  await theme.selectOption('dark')
  await scheme(notes, 'dark')
  await scheme(account, 'dark')

  // The menu leads from the vault to the account page and back, signed in all along.
  await vault.locator('nav.apps').getByRole('link', { name: 'Account' }).click()
  await vault.getByText('Signed in as davide').waitFor()
  assert.equal(vault.url(), accountPage)
  assert.equal(await vault.locator('nav.apps a[aria-current]').innerText(), 'Account')
  await vault.locator('nav.apps').getByRole('link', { name: 'Passwords' }).click()
  await vault.locator('.sidebar').waitFor()
  assert.equal(vault.url(), vaultPage)

  // Signing out anywhere is signing out everywhere, and says what would be
  // lost with it; signing in anywhere is signing in everywhere.
  await context.setOffline(true)
  await theme.selectOption('light')
  await account.getByText(/Could not save the theme/).waitFor()
  assert.equal(await theme.inputValue(), 'dark')
  await scheme(account, 'dark')
  await notes.getByRole('button', { name: 'New note' }).first().click()
  await notes.locator('.cm-content').click()
  await notes.keyboard.type('not sent yet')
  await notes.locator('.status', { hasText: 'waiting' }).waitFor()
  await vault.getByRole('button', { name: 'Settings' }).click()
  assert.equal(await vault.getByRole('button', { name: 'Sign out', exact: true }).count(), 0, 'signing out is on the account page only')
  await vault.getByRole('button', { name: 'Close' }).click()
  let asked = ''
  account.once('dialog', (dialog) => { asked = dialog.message(); dialog.dismiss() })
  await account.getByRole('button', { name: 'Sign out', exact: true }).click()
  assert.match(asked, /change.* to your notes/, 'the account page knows of the notes not sent')
  assert.equal(await vault.locator('.sidebar').isVisible(), true)
  assert.equal(await notes.locator('.sidebar').isVisible(), true)
  await context.setOffline(false)
  await notes.locator('.status', { hasText: 'All changes saved' }).waitFor()
  // A login still being typed, saved nowhere yet, counts too.
  await vault.getByRole('button', { name: 'New login' }).first().click()
  await vault.getByLabel('Name', { exact: true }).fill('Half typed')
  asked = ''
  account.once('dialog', (dialog) => { asked = dialog.message(); dialog.dismiss() })
  await account.getByRole('button', { name: 'Sign out', exact: true }).click()
  assert.match(asked, /1 change to your logins/, 'the account page knows of the login being typed')
  await vault.getByRole('button', { name: 'Save', exact: true }).click()
  await vault.locator('.status', { hasText: 'All changes saved' }).waitFor()
  // The note and the login are on the server now, and the count follows the apps' syncing.
  await account.getByText(/^[1-9]\d* items?: your notes/).waitFor()
  await picture(account, 'items')
  account.on('dialog', (dialog) => dialog.accept())
  await account.getByRole('button', { name: 'Sign out', exact: true }).click()
  await vault.getByRole('button', { name: 'Sign in' }).waitFor()
  await notes.getByRole('button', { name: 'Sign in' }).waitFor()
  await account.getByRole('button', { name: 'Sign in' }).waitFor()
  await eventually(async () => assert.deepEqual(await databases(), []), 'nothing of the account is left')
  assert.equal(await account.evaluate(() => localStorage.getItem('mysync.theme')), null)
  await scheme(notes, 'light')
  assert.deepEqual(await account.evaluate(() => Object.keys(localStorage).filter((key) => key.startsWith('mysync.synced.'))), [])
  assert.equal(await account.getByLabel('Username').inputValue(), 'davide')

  // A wrong password is told; the right one opens the account, and the apps.
  await account.getByLabel('Password', { exact: true }).fill('not the password')
  await account.getByRole('button', { name: 'Sign in' }).click()
  await account.getByText('Wrong username or password.').waitFor()
  await account.getByLabel('Password', { exact: true }).fill(first)
  await account.getByRole('button', { name: 'Sign in' }).click()
  await account.getByText('Signed in as davide').waitFor()
  await vault.locator('.sidebar').waitFor()
  await notes.locator('.notes li', { hasText: 'not sent yet' }).waitFor()
  await scheme(notes, 'dark')
  assert.equal(await theme.inputValue(), 'dark')

  // Signing out everywhere else: this browser stays signed in, another one
  // is signed out and gets back in with the same password.
  const elsewhere = await open('elsewhere', vaultPage)
  await fill(elsewhere, first)
  await elsewhere.getByRole('button', { name: 'Sign in' }).click()
  await elsewhere.locator('.sidebar').waitFor()
  await scheme(elsewhere, 'dark')
  const phone = await open('phone', vaultPage, 'Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Mobile/15E148 Safari/604.1')
  await fill(phone, first)
  await phone.getByRole('button', { name: 'Sign in' }).click()
  await phone.locator('.sidebar').waitFor()

  // The account page lists every sign-in, this browser's first and without
  // a button: it cannot be ended from the list by mistake.
  await account.reload()
  const devices = account.locator('.devices li')
  await eventually(async () => assert.equal(await devices.count(), 3), 'three sign-ins are listed')
  assert.match(await devices.first().innerText(), /^Chrome on \w+\s*This browser\s+Signed in today at .+ · in use now$/)
  assert.equal(await devices.first().getByRole('button').count(), 0)
  await account.locator('.devices li', { hasText: 'Safari on iPhone' }).getByText(/last used today at/).waitFor()
  await picture(account, 'signed-in-list', true)
  // One of them is signed out (the page asks first; the answer is yes, see
  // above): only that one, and it gets back in with the same password.
  await account.getByRole('button', { name: 'Sign out Safari on iPhone' }).click()
  await account.getByText('Safari on iPhone is signed out.').waitFor()
  await eventually(async () => assert.equal(await devices.count(), 2), 'the sign-in is off the list')
  await phone.evaluate(() => window.myvault.vault.syncNow())
  await phone.getByText('Please sign in again.').waitFor()
  await elsewhere.evaluate(() => window.myvault.vault.syncNow())
  await elsewhere.locator('.sidebar').waitFor()
  assert.equal(await elsewhere.getByText('Please sign in again.').count(), 0)
  await fill(phone, first)
  await phone.getByRole('button', { name: 'Sign in' }).click()
  await phone.locator('.sidebar').waitFor()
  await phone.context().close()

  await account.getByRole('button', { name: 'Sign out all others' }).click()
  await account.getByText('Your other devices and browsers are signed out. This one stays signed in.').waitFor()
  await eventually(async () => assert.equal(await devices.count(), 1), 'only this browser is left on the list')
  assert.equal(await account.getByRole('button', { name: 'Sign out all others' }).isVisible(), false)
  await picture(account, 'others-signed-out')
  await elsewhere.evaluate(() => window.myvault.vault.syncNow())
  await elsewhere.getByText('Please sign in again.').waitFor()
  await account.reload()
  await account.getByText('Signed in as davide').waitFor()
  await fill(elsewhere, first)
  await elsewhere.getByRole('button', { name: 'Sign in' }).click()
  await elsewhere.locator('.sidebar').waitFor()

  // A new password: this browser stays signed in, another one is signed out.
  await account.getByRole('button', { name: 'Change…' }).click()
  await account.getByLabel('Current password').fill('not the password')
  await account.getByLabel('New password', { exact: true }).fill(second)
  await account.getByLabel('Repeat new password').fill(second)
  await picture(account, 'password')
  await account.getByRole('button', { name: 'Change password' }).click()
  await account.getByText('The current password is not right.').waitFor()
  await account.getByLabel('Current password').fill(first)
  await account.getByRole('button', { name: 'Change password' }).click()
  await account.getByText('Your password is changed. Your other devices will ask for the new one.').waitFor()
  await picture(account, 'password-changed')
  await elsewhere.evaluate(() => window.myvault.vault.syncNow())
  await elsewhere.getByText('Please sign in again.').waitFor()
  await fill(elsewhere, first)
  await elsewhere.getByRole('button', { name: 'Sign in' }).click()
  await elsewhere.getByText('Wrong username or password.').waitFor()
  await elsewhere.getByLabel('Password', { exact: true }).fill(second)
  await elsewhere.getByRole('button', { name: 'Sign in' }).click()
  await elsewhere.locator('.sidebar').waitFor()
  await vault.reload()
  await vault.locator('.sidebar').waitFor()

  // Two-step sign-in, on: the next sign-in asks for a code.
  await account.getByRole('button', { name: 'Turn on…' }).click()
  await account.getByLabel('Current password').fill('not the password')
  await account.getByRole('button', { name: 'Continue' }).click()
  await account.getByText('The current password is not right.').waitFor()
  await account.getByLabel('Current password').fill(second)
  await account.getByRole('button', { name: 'Continue' }).click()
  const key = (await account.locator('.secret').innerText()).replace(/\s/g, '')
  const bits = [...key].map((c) => 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'.indexOf(c).toString(2).padStart(5, '0')).join('')
  const secret = Buffer.from(bits.match(/.{8}/g).map((byte) => parseInt(byte, 2)))
  // The three codes below are for the step before, this step and the next, which the server
  // only takes while the clock is still in this 30 second step: start with most of one left.
  const left = 30000 - (Date.now() % 30000)
  if (left < 20000) await new Promise((done) => setTimeout(done, left + 500))
  const step = Math.floor(Date.now() / 30000)
  await picture(account, 'two-step')
  await account.getByLabel('Then enter the code the app shows').fill('000000')
  await account.getByRole('button', { name: 'Turn on', exact: true }).click()
  await account.getByText('That code is not right').waitFor()
  await account.getByLabel('Then enter the code the app shows').fill(codeAt(secret, step - 1))
  await account.getByRole('button', { name: 'Turn on', exact: true }).click()
  await account.getByText('Two-step sign-in is on.').waitFor()
  await account.getByText('On: signing in asks for a code').waitFor()
  await picture(account, 'two-step-on')
  await account.getByRole('button', { name: 'Sign out', exact: true }).click()
  await vault.getByRole('button', { name: 'Sign in' }).waitFor()
  await account.getByLabel('Password', { exact: true }).fill(second)
  await account.getByRole('button', { name: 'Sign in' }).click()
  await account.getByText('Enter the code from your authenticator app.').waitFor()
  await account.getByLabel('Code from your authenticator app').fill(codeAt(secret, step))
  await account.getByRole('button', { name: 'Sign in' }).click()
  await account.getByText('On: signing in asks for a code').waitFor()

  // And off again.
  await account.getByRole('button', { name: 'Turn off…' }).click()
  await account.getByLabel('Code from your authenticator app').fill(codeAt(secret, step + 1))
  await account.getByRole('button', { name: 'Turn off', exact: true }).click()
  await account.getByText('Off: signing in asks for your password only.').waitFor()

  console.log('account e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  for (const web of webs) web.close()
  rmSync(dir, { recursive: true, force: true, maxRetries: 5 })
}
