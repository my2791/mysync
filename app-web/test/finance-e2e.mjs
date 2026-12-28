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
const financeOrigin = `${site}/finance/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-finance-e2e-'))
const shots = process.env.SHOTS
const binary = process.env.MYSYNC_BIN || join(root, 'target/debug/mysync')

const types = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.wasm': 'application/wasm',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.webmanifest': 'application/manifest+json',
}
const web = createServer((request, response) => {
  const path = normalize(new URL(request.url, site).pathname).replace(/\/$/, '/index.html')
  try {
    const body = readFileSync(join(root, 'app-web', 'dist', path))
    response.writeHead(200, { 'content-type': types[extname(path)] || 'application/octet-stream' }).end(body)
  } catch {
    response.writeHead(404).end()
  }
}).listen(Number(new URL(site).port), '127.0.0.1')

const server = spawn(binary, [], {
  env: {
    ...process.env,
    MYSYNC_LISTEN: `127.0.0.1:${port}`,
    MYSYNC_DATA: join(dir, 'db.sqlite'),
    MYSYNC_ORIGINS: site,
    MYSYNC_REGISTRATION: 'first',
  },
  stdio: ['ignore', 'inherit', 'inherit'],
})
for (let i = 0; ; i++) {
  try {
    if ((await fetch(`${api}/v1/health`)).ok) break
  } catch {}
  if (i > 100) throw new Error('the server did not start')
  await new Promise((r) => setTimeout(r, 100))
}

const browser = await chromium.launch({ executablePath: process.env.CHROMIUM })
try {
  const page = await browser.newPage({ viewport: { width: 1400, height: 1000 } })
  page.setDefaultTimeout(10000)
  page.on('pageerror', (e) => {
    throw e
  })
  page.on('dialog', (d) => d.accept())
  const click = (name) => page.getByRole('button', { name, exact: true }).click()
  const shot = async (name) => shots && page.screenshot({ path: join(shots, name + '.png'), fullPage: true })
  // The receiving browser may have a shorter currency list than the originating device.
  await page.addInitScript(() => {
    const supported = Intl.supportedValuesOf
    Intl.supportedValuesOf = (key) => supported(key).filter((code) => code !== 'XAU')
  })
  await page.goto(financeOrigin)
  await page.locator('.worth').waitFor()
  await shot('overview')
  assert.equal(await page.locator('.sidebar nav.apps [aria-current]').innerText(), 'Finance')
  assert.equal(await page.locator('.filters .selected').innerText(), 'Overview')
  await page.getByLabel('Search finance records').fill('VT')
  await click('Edit Vanguard Total World (VT)')
  await page.getByRole('dialog').waitFor()
  await page.keyboard.press('Escape')
  await page.getByLabel('Search finance records').clear()
  await click('Settings')
  await page.locator('dialog.settings a[href="../account/"]').waitFor()
  await click('Close')
  await click('Simulations')
  const end = page.locator('.forecast .big')
  const before = await end.textContent()
  await page.getByLabel('Salary').uncheck()
  assert.notEqual(before, await end.textContent())
  await shot('simulation')
  await page.setViewportSize({ width: 390, height: 840 })
  assert.equal(await page.locator('.sidebar').isVisible(), false)
  await click('‹ Finance')
  await shot('sidebar')
  assert.equal(await page.locator('.pane').isVisible(), false)
  await click('Simulations')
  assert.equal(await page.getByLabel('Salary').isChecked(), false)
  await click('‹ Finance')
  await click('Overview')
  await shot('mobile')
  assert.ok(await page.evaluate(() => document.body.scrollWidth <= innerWidth))
  await click('‹ Finance')
  await click('Payments')
  await click('＋ Add payment')
  await page.getByLabel('Name', { exact: true }).fill('Trip')
  await page.getByLabel('Amount').fill('1500')
  await click('Save')
  await page.getByText('Trip', { exact: true }).click()
  await page.getByLabel('Amount').fill('1600')
  await click('Save changes')
  await page.locator('.record').filter({ hasText: 'Trip' }).filter({ hasText: '600.00' }).click()
  await click('Delete')
  await page.getByText('Trip', { exact: true }).waitFor({ state: 'detached' })
  await page.getByLabel('Reporting currency').selectOption('EUR')
  await page.getByText(/Add a EUR exchange rate/).waitFor()
  await click('Manage rates')
  await click('＋ Add rate')
  await page.locator('dialog select').selectOption('EUR')
  await page.route('https://api.frankfurter.dev/**', (route) =>
    route.fulfill({ json: { base: 'EUR', quote: 'CHF', rate: 0.95 } }),
  )
  await click('Fetch exchange rate')
  await page.getByText(/Retrieved/).waitFor()
  await click('Save')
  await click('‹ Finance')
  await click('Overview')
  assert.match(await page.locator('.big').textContent(), /EUR 329.873.68/)
  await page.getByLabel('Reporting currency').selectOption('CHF')
  await click('‹ Finance')
  await click('Accounts')
  await click('＋ Add account')
  await page.getByLabel('Name', { exact: true }).fill('Gold')
  await page.getByLabel('Cash balance').fill('3')
  // Simulate the originating device offering XAU, then reopen with the browser's own list.
  const code = page.locator('dialog select')
  await code.evaluate((select) => select.add(new Option('XAU', 'XAU')))
  await code.selectOption('XAU')
  await click('Save')
  await page.locator('.ledger .record').filter({ hasText: 'Gold' }).click()
  assert.equal(await code.inputValue(), 'XAU')
  await page.getByLabel('Name', { exact: true }).fill('Gold savings')
  await click('Save changes')
  assert.match(await page.locator('.ledger .record').filter({ hasText: 'Gold savings' }).innerText(), /XAU 3\.00/)
  await page.goto(notesOrigin)
  const password = 'correct horse battery'
  await page.getByLabel('Server').fill(api)
  await page.getByLabel('Server').blur()
  await click('Create an account')
  await page.getByLabel('Username').fill('davide')
  await page.getByLabel('Password', { exact: true }).fill(password)
  await page.getByLabel('Repeat password').fill(password)
  await click('Create account')
  await page.locator('.shell').waitFor()
  await page.goto(financeOrigin)
  await click('‹ Finance')
  await click('Accounts')
  await click('＋ Add account')
  await page.getByLabel('Name', { exact: true }).fill('Savings')
  await page.getByLabel('Cash balance').fill('52000')
  const today = await page.evaluate(() =>
    new Date(Date.now() - new Date().getTimezoneOffset() * 60000).toISOString().slice(0, 10),
  )
  assert.equal(await page.getByLabel('Balance as of').inputValue(), today)
  await page.getByLabel('Balance as of').fill('2024-02-29')
  await click('Save')
  await page.locator('.ledger').getByText('Savings').waitFor()
  await page.getByText('As of 29 Feb 2024').waitFor()
  await click('‹ Finance')
  await click('Payments')
  await click('＋ Add payment')
  await page.getByLabel('Name', { exact: true }).fill('Rent')
  await page.getByLabel('Amount').fill('1800')
  await page.getByLabel('Frequency').selectOption('Monthly')
  await click('Save')
  await click('‹ Finance')
  await click('Investments')
  await click('＋ Add investment')
  await page.getByLabel('Name or ticker').fill('World ETF')
  assert.equal(await page.locator('dialog input[type=password]').count(), 0)
  assert.equal(await page.locator('dialog input[type=text], dialog input:not([type])').count(), 1)
  await page.getByLabel('Units').fill('0.0015')
  await page.getByLabel('Unit price').fill('60000')
  assert.equal(await page.getByLabel('Price as of').inputValue(), today)
  await page.getByLabel('Price as of').fill('2024-03-01')
  await page.getByLabel('Account (optional)').selectOption({ label: 'Savings' })
  await shot('investment-form')
  await click('Save')
  assert.match(await page.locator('.record').innerText(), /0\.0015 × CHF 60000/)
  await click('‹ Finance')
  await click('Loans')
  await click('＋ Add loan')
  await page.getByLabel('Name', { exact: true }).fill('Portfolio credit')
  await page.getByLabel('Outstanding balance').fill('36')
  await page.getByLabel('Balance as of').fill('2024-03-02')
  await page.getByLabel('Credit limit').fill('100')
  await page.getByLabel('Annual rate (%)').fill('2.5')
  assert.equal(await page.getByLabel('Interest as of').isDisabled(), true)
  await page.getByLabel('Accrued interest').fill('2')
  assert.equal(await page.getByLabel('Interest as of').inputValue(), today)
  await page.getByLabel('Interest as of').fill('2024-03-01')
  await page.getByRole('checkbox', { name: /^Savings/ }).check()
  assert.equal(await page.getByRole('checkbox', { name: /^World ETF/ }).isChecked(), true)
  assert.equal(await page.getByRole('checkbox', { name: /^World ETF/ }).isDisabled(), true)
  await page.getByRole('checkbox', { name: /^Savings/ }).uncheck()
  assert.equal(await page.getByRole('checkbox', { name: /^World ETF/ }).isChecked(), false)
  await page.getByRole('checkbox', { name: /^World ETF/ }).check()
  await shot('loan-form')
  await click('Save')
  assert.match(await page.locator('.creditLine').innerText(), /40.0% LTV/)
  assert.match(await page.locator('.record').innerText(), /Accrued interest · CHF 2.00 as of 1 Mar 2024/)
  await shot('loan')
  await click('Run a simulation →')
  await page.getByLabel('Fund living costs').selectOption({ label: 'Portfolio credit' })
  await page.getByLabel('Monthly draw').fill('1')
  await page.getByLabel('Interest when due').selectOption('Capitalise interest')
  await page.getByLabel('Market drop').fill('30')
  await page.getByLabel('Month of drop').fill('4')
  await page
    .locator('.callout')
    .getByText(/First margin call · month 4/)
    .waitFor()
  assert.match(await page.locator('.forecast .marginMarker').getAttribute('title'), /month 4/)
  await page.getByLabel('Month of drop').fill('1')
  await page
    .locator('.callout')
    .getByText(/First margin call · month 1/)
    .waitFor()
  assert.match(await page.locator('.callout').innerText(), /CHF 4.50 required/)
  assert.match(await page.locator('.forecast .loanMetrics').innerText(), /Capitalised\s+CHF [1-9]/)
  assert.ok(await page.evaluate(() => document.body.scrollWidth <= innerWidth))
  await page.setViewportSize({ width: 1400, height: 1000 })
  await shot('loan-simulation')
  const credit = page.getByRole('checkbox', { name: /Portfolio credit/ })
  await credit.focus()
  await page.keyboard.press('Space')
  assert.ok(await credit.evaluate((input) => document.activeElement === input))
  assert.equal(await page.getByLabel('Fund living costs').count(), 0)
  await page.keyboard.press('Space')
  assert.equal(await page.getByLabel('Fund living costs').inputValue(), '')
  await click('Reset')
  assert.equal(await page.getByLabel('Fund living costs').inputValue(), '')
  await page.setViewportSize({ width: 390, height: 840 })
  await click('‹ Finance')
  await page.locator('.status').click()
  await page.locator('.status[data-kind=ok]').waitFor()
  const other = await browser.newPage()
  await other.goto(financeOrigin)
  await other.getByRole('button', { name: 'Sign in' }).click()
  await other.getByLabel('Server').fill(api)
  await other.getByLabel('Username').fill('davide')
  await other.getByLabel('Password').fill(password)
  await other.getByRole('button', { name: 'Sign in' }).click()
  await other.getByText('Rent', { exact: true }).waitFor()
  assert.match(await other.locator('.big').textContent(), /52.052/)
  assert.match(await other.locator('.creditLine').innerText(), /40.0% LTV/)
  await other.getByRole('button', { name: 'Accounts', exact: true }).click()
  await other.locator('.ledger .record').filter({ hasText: 'Savings' }).click()
  assert.equal(await other.getByLabel('Balance as of').inputValue(), '2024-02-29')
  await other.keyboard.press('Escape')
  await other.getByRole('button', { name: 'Investments', exact: true }).click()
  await other.getByText('As of 1 Mar 2024').click()
  assert.equal(await other.getByLabel('Name or ticker').inputValue(), 'World ETF')
  assert.equal(await other.getByLabel('Price as of').inputValue(), '2024-03-01')
  assert.equal(await other.getByLabel('Account (optional)').locator('option:checked').innerText(), 'Savings')
  await other.getByLabel('Unit price').fill('61000')
  await other.getByLabel('Price as of').fill('2024-03-03')
  await other.getByRole('button', { name: 'Save changes' }).click()
  await other.getByText('As of 3 Mar 2024').waitFor()
  await other.getByRole('button', { name: 'Loans', exact: true }).click()
  await other.getByText('As of 2 Mar 2024').waitFor()
  await other.locator('.record').click()
  assert.equal(await other.getByLabel('Outstanding balance').inputValue(), '36')
  assert.equal(await other.getByLabel('Balance as of').inputValue(), '2024-03-02')
  assert.equal(await other.getByLabel('Capitalise interest').isChecked(), false)
  assert.equal(await other.getByRole('checkbox', { name: /^World ETF/ }).isChecked(), true)
  assert.equal(await other.getByLabel('Accrued interest').inputValue(), '2')
  assert.equal(await other.getByLabel('Interest as of').inputValue(), '2024-03-01')
  await other.getByLabel('Accrued interest').fill('0')
  await other.getByRole('checkbox', { name: /^Savings/ }).check()
  await other.getByRole('button', { name: 'Save changes' }).click()
  assert.match(await other.locator('.creditLine').innerText(), /52.091.50 pledged/)
  await other.locator('.record').click()
  assert.equal(await other.getByLabel('Accrued interest').inputValue(), '0')
  assert.equal(await other.getByLabel('Interest as of').inputValue(), '2024-03-01')
  assert.equal(await other.getByRole('checkbox', { name: /^Savings/ }).isChecked(), true)
  assert.equal(await other.getByRole('checkbox', { name: /^World ETF/ }).isDisabled(), true)
  await other.getByRole('checkbox', { name: /^Savings/ }).uncheck()
  assert.equal(await other.getByRole('checkbox', { name: /^World ETF/ }).isChecked(), false)
  await other.keyboard.press('Escape')
  await other.locator('.status').click()
  await other.locator('.status[data-kind=ok]').waitFor()
  await other.getByLabel('Reporting currency').selectOption('USD')
  await other.goto(site + '/account/')
  await other.getByRole('button', { name: 'Sign out', exact: true }).click()
  await other.getByRole('button', { name: 'Sign in', exact: true }).waitFor()
  assert.equal(await other.evaluate(() => localStorage.getItem('myfinance.currency')), null)
  console.log('MyFinance e2e passed')
} finally {
  await browser.close()
  server.kill()
  web.close()
  rmSync(dir, { recursive: true, force: true })
}
