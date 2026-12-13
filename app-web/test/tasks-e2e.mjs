// End-to-end test of the tasks: the notes app and the tasks as two
// folders of one site, and a real server on an origin of its own, as in
// production.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/tasks-e2e.mjs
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
const tasksOrigin = `${site}/tasks/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-tasks-e2e-'))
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
  const context = await browser.newContext({ viewport: { width: 1100, height: 700 } })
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
const saved = async (page, app = 'mytasks', store = 'tasks') => {
  await page.evaluate(async ([app, store]) => {
    const records = window[app][store]
    for (let i = 0; i < 100 && (records.unsent || records.syncing); i++) {
      await records.syncNow()
      await new Promise((r) => setTimeout(r, 50))
    }
    if (records.unsent) throw new Error('changes were not sent')
  }, [app, store])
}
const sync = (page) => page.evaluate(() => window.mytasks.tasks.syncNow())
const model = (page, call, ...args) => page.evaluate(([call, args]) => window.mytasks.tasks[call](...args), [call, args])
const titles = (page) => page.locator('.tasks .title').allInnerTexts()
const view = (page, name) => page.locator('.views button', { hasText: name }).click()
// What the sidebar says is where: `{ Today: '1', Inbox: '' }`.
const counts = (page) =>
  page.locator('.views li:not(.label):not(.new) button').evaluateAll((buttons) =>
    Object.fromEntries(buttons.map((button) => [button.querySelector('.name').textContent, button.querySelector('.count').textContent])))
const add = async (page, title) => {
  await page.getByLabel('Add a task').fill(title)
  await page.getByRole('button', { name: 'Add', exact: true }).click()
  await page.locator('.tasks .title', { hasText: title }).waitFor()
}
const field = (page, name) => page.locator(`dialog.task [name=${name}]`)
const shot = async (page, name) => shots && page.screenshot({ path: join(shots, `tasks-${name}.png`) })
// The day so many days from today, as the app writes it, where the browser is.
const day = (page, offset) => page.evaluate((offset) => {
  const date = new Date()
  date.setDate(date.getDate() + offset)
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`
}, offset)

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
  await notes.page.keyboard.type('a note, not a task')
  await saved(notes.page, 'mysync', 'notes')
  // The menu leads from the notes to the tasks.
  assert.equal(await notes.page.locator('nav.apps a', { hasText: 'Tasks' }).getAttribute('href'), '../tasks/')

  // The tasks sign in to the same account, and start with nothing.
  const a = await device('A', tasksOrigin)
  await shot(a.page, '1-sign-in')
  await signIn(a.page)
  await a.page.getByText('Nothing is due today.').waitFor()

  // A task added under Today is due today, and is in the inbox.
  await add(a.page, 'Buy milk')
  assert.equal((await model(a.page, 'due'))[0].due, await day(a.page, 0))
  assert.deepEqual(await counts(a.page), { Today: '1', Upcoming: '', Inbox: '1' })
  assert.match(await a.page.locator('.tasks .meta').innerText(), /Today · Inbox$/)

  // A list, and a task in it that comes round every week. It was due yesterday.
  await a.page.getByRole('button', { name: '+ New list' }).click()
  await a.page.getByLabel('Name of the list').fill('Home')
  await a.page.getByRole('button', { name: 'Make the list' }).click()
  await a.page.locator('.pane h2', { hasText: 'Home' }).waitFor()
  await add(a.page, 'Put the bins out')
  await add(a.page, 'Fix the tap')
  await a.page.locator('.tasks .title', { hasText: 'Put the bins out' }).click()
  await field(a.page, 'title').fill(' ')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.task .message', { hasText: 'A task needs a title.' }).waitFor()
  await field(a.page, 'title').fill('Put the bins out')
  await field(a.page, 'notes').fill('the green one too')
  await field(a.page, 'unit').selectOption('week')
  assert.equal(await field(a.page, 'due').inputValue(), await day(a.page, 0), 'a task that repeats gets a day to start from')
  await field(a.page, 'due').fill(await day(a.page, -1))
  await shot(a.page, '2-edit')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('.tasks .meta', { hasText: 'Yesterday · Every week' }).waitFor()
  assert.deepEqual(await titles(a.page), ['Put the bins out', 'Fix the tap'])
  assert.deepEqual(await counts(a.page), { Today: '2', Upcoming: '', Inbox: '1', Home: '2' })
  await shot(a.page, '3-list')

  // Ticked off, it is due a week after the day it was due; the tick can be taken back.
  await a.page.getByRole('checkbox', { name: 'Done: Put the bins out' }).click()
  await a.page.locator('.toast', { hasText: '“Put the bins out” is due again' }).waitFor()
  const bins = (await model(a.page, 'tasksIn', (await model(a.page, 'lists'))[0].id)).find((task) => task.title === 'Put the bins out')
  assert.deepEqual([bins.due, bins.lastDone, bins.doneAt], [await day(a.page, 6), await day(a.page, 0), null])

  // A task waits for another, in another list: it says so until that one is done.
  const tap = a.page.locator('.tasks li', { hasText: 'Fix the tap' })
  await tap.locator('.title').click()
  await field(a.page, 'find').fill('bins')
  await a.page.locator('dialog.task .found .none').waitFor()
  assert.equal(await a.page.locator('dialog.task .found button').count(), 0, 'a task that repeats is not offered')
  await field(a.page, 'find').fill('milk')
  await a.page.locator('dialog.task .found button', { hasText: 'Buy milk' }).click()
  await a.page.locator('dialog.task .chosen li', { hasText: 'Buy milk' }).waitFor()
  await shot(a.page, '2b-waiting-for')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('.tasks li.waiting .meta', { hasText: 'After: Buy milk' }).waitFor()
  await shot(a.page, '3b-waiting')
  const milk = (await model(a.page, 'tasksIn', ''))[0]
  assert.deepEqual(milk.blocks, ['Fix the tap'])
  // The other way round is refused, in words.
  await view(a.page, 'Inbox')
  await a.page.locator('.tasks .title', { hasText: 'Buy milk' }).click()
  await a.page.locator('dialog.task .hint', { hasText: 'Waiting for this one: Fix the tap.' }).waitFor()
  await field(a.page, 'find').fill('tap')
  await field(a.page, 'find').press('Enter')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.task .message', { hasText: '“Fix the tap” is waiting for this task already.' }).waitFor()
  await a.page.getByRole('button', { name: 'Do not wait for: Fix the tap' }).click()
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.task').waitFor({ state: 'detached' })
  await view(a.page, 'Home')
  await model(a.page, 'complete', milk.id)
  await tap.locator('.meta', { hasText: 'After' }).waitFor({ state: 'detached' })
  await model(a.page, 'reopen', milk.id)
  await tap.locator('.meta', { hasText: 'After: Buy milk' }).waitFor()
  await tap.locator('.title').click()
  await a.page.getByRole('button', { name: 'Do not wait for: Buy milk' }).click()
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.task').waitFor({ state: 'detached' })
  assert.equal(await a.page.locator('.tasks li.waiting').count(), 0)
  await a.page.locator('.toast').getByRole('button', { name: 'Undo' }).click()
  await a.page.locator('.tasks .meta', { hasText: 'Yesterday · Every week' }).waitFor()
  assert.equal((await model(a.page, 'task', bins.id)).lastDone, null)

  // A task that does not repeat is done, and kept under the list.
  await a.page.getByRole('checkbox', { name: 'Done: Fix the tap' }).click()
  await a.page.getByRole('button', { name: 'Show done (1)' }).click()
  await a.page.locator('.tasks li.done .title', { hasText: 'Fix the tap' }).waitFor()
  await a.page.getByRole('checkbox', { name: 'Not done: Fix the tap' }).click()
  await eventually(async () => assert.deepEqual(await titles(a.page), ['Put the bins out', 'Fix the tap']), 'it is to do again')
  await a.page.getByRole('checkbox', { name: 'Done: Fix the tap' }).click()
  await saved(a.page)

  // A second device has it all. Both tick the weekly task off before they sync: one task, due once.
  // Until its first sync is through it says that the tasks are on their way, not that there are none.
  const b = await device('B', tasksOrigin)
  let letThrough
  const held = new Promise((resolve) => { letThrough = resolve })
  await b.page.route(`${api}/v1/sync`, async (route) => { await held; await route.continue() })
  await signIn(b.page)
  await b.page.getByText('Fetching your tasks…').waitFor()
  assert.equal(await b.page.locator('.status').textContent(), 'Fetching…')
  if (shots) await b.page.screenshot({ path: join(shots, 'tasks-fetching.png') })
  letThrough()
  await b.page.locator('.tasks .title', { hasText: 'Put the bins out' }).waitFor()
  await b.page.locator('.status', { hasText: 'All changes saved' }).waitFor()
  assert.equal(await b.page.getByText('Fetching your tasks…').count(), 0)
  assert.deepEqual(await titles(b.page), ['Put the bins out', 'Buy milk'])
  for (const each of [a, b]) await each.context.setOffline(true)
  await a.page.getByRole('checkbox', { name: 'Done: Put the bins out' }).click()
  await b.page.getByRole('checkbox', { name: 'Done: Put the bins out' }).click()
  await b.page.getByRole('checkbox', { name: 'Done: Buy milk' }).click()
  await b.page.getByText('Nothing is due today.').waitFor()
  for (const each of [a, b]) await each.context.setOffline(false)
  await saved(a.page)
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.deepEqual(await counts(a.page), { Today: '', Upcoming: '1', Inbox: '', Home: '1' }), 'B’s ticks reach A')
  await view(a.page, 'Upcoming')
  assert.deepEqual(await titles(a.page), ['Put the bins out'])
  assert.equal((await model(a.page, 'upcoming'))[0].due, await day(a.page, 6))
  await shot(a.page, '4-upcoming')

  // The notes app has the tasks in its replica and shows none of them.
  await notes.page.evaluate(() => window.mysync.notes.syncNow())
  await eventually(async () => assert.equal(await notes.page.evaluate(() => JSON.parse(window.mysync.notes.replica.task_lists('2026-01-01')).length), 1), 'the list reaches the notes app’s replica')
  assert.equal(await notes.page.locator('.notes .title').count(), 1)

  // Deleting the list puts its tasks in the bin; one restored is in the inbox.
  await view(a.page, 'Home')
  await a.page.getByRole('button', { name: 'Rename' }).click()
  await a.page.getByLabel('Name of the list').fill('House')
  await a.page.locator('dialog').getByRole('button', { name: 'Rename' }).click()
  await a.page.locator('.pane h2', { hasText: 'House' }).waitFor()
  await a.page.getByRole('button', { name: 'Delete list' }).click()
  await a.page.locator('.toast', { hasText: '“House” is deleted; 2 tasks went to the bin.' }).waitFor()
  await a.page.locator('.pane h2', { hasText: 'Inbox' }).waitFor()
  await view(a.page, 'Bin')
  await shot(a.page, '5-bin')
  await a.page.getByRole('button', { name: 'Restore: Put the bins out' }).click()
  await a.page.locator('.toast', { hasText: 'is back in the inbox' }).waitFor()
  await a.page.getByRole('button', { name: 'Empty bin' }).click()
  await a.page.locator('.toast', { hasText: '1 task deleted for good.' }).waitFor()
  assert.deepEqual(await counts(a.page), { Today: '', Upcoming: '1', Inbox: '1' })

  // Deleted from its form, a task goes to the bin, and comes back with Undo.
  await view(a.page, 'Inbox')
  await a.page.locator('.tasks .title', { hasText: 'Put the bins out' }).click()
  await a.page.getByRole('button', { name: 'Delete', exact: true }).click()
  await a.page.getByText('Nothing to do here.').waitFor()
  await a.page.locator('.toast').getByRole('button', { name: 'Undo' }).click()
  await a.page.locator('.tasks .title', { hasText: 'Put the bins out' }).waitFor()
  await saved(a.page)

  // With no connection the tasks still open and take a new one.
  await a.page.evaluate(() => navigator.serviceWorker.ready)
  await eventually(async () => assert.ok(await a.page.evaluate(() => !!navigator.serviceWorker.controller)), 'the copy of the app is ready')
  webDown = true
  await a.context.setOffline(true)
  await a.page.reload()
  await a.page.getByText('Nothing is due today.').waitFor()
  await add(a.page, 'Made offline')
  await a.page.locator('.status', { hasText: 'Offline — 1 change waiting' }).waitFor()
  webDown = false
  await a.context.setOffline(false)
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.deepEqual((await model(b.page, 'due')).map((task) => task.title), ['Made offline']), 'everything reaches B')
  assert.deepEqual(await counts(b.page), { Today: '1', Upcoming: '1', Inbox: '2' })

  if (shots) {
    // On a phone: the tasks, then the lists.
    await a.page.setViewportSize({ width: 390, height: 760 })
    await shot(a.page, '6-phone-today')
    await a.page.getByRole('button', { name: 'Back to the lists' }).click()
    await shot(a.page, '7-phone-lists')
  }

  // All tasks leave as one JSON file, readable without mysync.
  await b.page.getByRole('button', { name: 'Settings' }).click()
  await shot(b.page, '8-settings')
  const [download] = await Promise.all([b.page.waitForEvent('download'), b.page.getByRole('button', { name: 'Export…' }).click()])
  assert.match(download.suggestedFilename(), /^mytasks-\d{4}-\d\d-\d\d\.json$/)
  const exported = JSON.parse(readFileSync(await download.path(), 'utf8'))
  assert.deepEqual([exported.format, exported.version, exported.lists], ['mytasks', 1, []])
  const inbox = Object.fromEntries(exported.inbox.map((task) => [task.title, task]))
  assert.deepEqual(Object.keys(inbox).sort(), await b.page.evaluate(() => [...window.mytasks.tasks.tasksIn(''), ...window.mytasks.tasks.doneIn('')].map((task) => task.title).sort()))
  assert.equal(inbox['Made offline'].done, null)
  assert.match(inbox['Made offline'].created, /^\d{4}-\d\d-\d\dT[\d:.]+Z$/)
  await b.page.locator('.toast', { hasText: `Exported ${exported.inbox.length} tasks. The file is not encrypted` }).waitFor()

  // Installable: the page names a manifest, and the manifest an icon.
  const manifest = await (await fetch(`${tasksOrigin}manifest.webmanifest`)).json()
  assert.equal(manifest.name, 'mytasks')
  assert.equal((await fetch(`${tasksOrigin}${manifest.icons[1].src}`)).status, 200)

  // A task that shows from a later day is kept out of today and its list
  // until then, and waits under Upcoming.
  await a.page.setViewportSize({ width: 1100, height: 700 })
  await view(a.page, 'Inbox')
  const before = await counts(a.page)
  await add(a.page, 'Pay the subscription')
  await a.page.locator('.tasks .title', { hasText: 'Pay the subscription' }).click()
  await field(a.page, 'due').fill(await day(a.page, 2))
  await field(a.page, 'showFrom').fill(await day(a.page, 3))
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.task .message', { hasText: 'A task cannot show from a day after the day it is due.' }).waitFor()
  await field(a.page, 'due').fill('')
  await shot(a.page, '9-show-from')
  await a.page.getByRole('button', { name: 'Save', exact: true }).click()
  await a.page.locator('dialog.task').waitFor({ state: 'detached' })
  assert.ok(!(await titles(a.page)).includes('Pay the subscription'))
  assert.deepEqual(await counts(a.page), { ...before, Upcoming: String(Number(before.Upcoming || 0) + 1) })
  await a.page.getByRole('button', { name: 'Show later (1)' }).click()
  await a.page.locator('.tasks li.later .meta', { hasText: /^From / }).waitFor()
  await shot(a.page, '10-later-in-list')
  await view(a.page, 'Upcoming')
  await a.page.locator('.tasks li.later', { hasText: 'Pay the subscription' }).waitFor()
  await shot(a.page, '11-upcoming')
  // Its day come, it is for today, due or not; one that repeats moves on with its due day.
  const fee = (await model(a.page, 'laterIn', ''))[0]
  await model(a.page, 'saveTask', fee.id, { title: fee.title, from: await day(a.page, 0), due: await day(a.page, 1), repeat: { every: 1, unit: 'week', afterDone: false } })
  await view(a.page, 'Today')
  const row = a.page.locator('.tasks li', { hasText: 'Pay the subscription' })
  await row.waitFor()
  assert.equal(await row.evaluate((li) => li.className), '')
  await a.page.getByRole('checkbox', { name: 'Done: Pay the subscription' }).click()
  await row.waitFor({ state: 'detached' })
  assert.deepEqual(await model(a.page, 'task', fee.id).then((task) => [task.from, task.due]), [await day(a.page, 7), await day(a.page, 8)])
  await a.page.locator('.toast').getByRole('button', { name: 'Undo' }).click()
  await row.waitFor()
  assert.deepEqual(await model(a.page, 'task', fee.id).then((task) => [task.from, task.due]), [await day(a.page, 0), await day(a.page, 1)])
  await model(a.page, 'trashTask', fee.id)
  await model(a.page, 'emptyBin')

  // Signing out says first what the server has not got, and leaves nothing
  // of the account's data in the browser.
  const leaving = await b.context.newPage()
  let asked = ''
  leaving.on('dialog', (dialog) => { asked = dialog.message(); dialog.accept() })
  await leaving.goto(`${site}/account/`)
  const signOut = leaving.getByRole('button', { name: 'Sign out', exact: true })
  await signOut.waitFor()
  await b.context.setOffline(true)
  await add(b.page, 'Not sent')
  await signOut.click()
  await b.page.getByRole('button', { name: 'Sign in' }).waitFor()
  assert.match(asked, /1 change to your tasks/)
  await b.context.setOffline(false)
  await leaving.close()
  await eventually(async () => assert.deepEqual(await b.page.evaluate(async () => [(await indexedDB.databases()).length, Object.keys(JSON.parse(localStorage.getItem('mysync.session'))).sort()]), [0, ['server', 'username']]), 'nothing of the account is left')

  console.log('tasks e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  for (const web of webs) web.close()
  rmSync(dir, { recursive: true, force: true })
}
