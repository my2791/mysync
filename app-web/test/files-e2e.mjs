import { spawn, execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, readdirSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { extname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'
import { chromium } from 'playwright'

const root = fileURLToPath(new URL('../..', import.meta.url))
const dir = mkdtempSync(join(tmpdir(), 'myfiles-'))
const port = 23000 + Math.floor(Math.random()*1000)
const api = 'http://127.0.0.1:' + port
const site = 'http://127.0.0.1:' + (port+1000)
const types = { '.html':'text/html', '.js':'text/javascript', '.css':'text/css', '.wasm':'application/wasm' }
const web = createServer((req,res) => {
  const path = new URL(req.url, site).pathname.replace(/\/$/, '/index.html')
  try {
    const body = readFileSync(join(root, 'app-web/dist', path))
    res.writeHead(200, {'content-type':types[extname(path)] || 'application/octet-stream'}).end(body)
  } catch { res.writeHead(404).end() }
}).listen(port+1000,'127.0.0.1')
const storage = join(dir,'objects')
// A disposable loopback S3 service with two buckets. No real provider credentials.
const s3 = process.env.TEST_LOCAL_S3
const remote = s3 ? 'fixture:objects' : process.env.TEST_RCLONE ? ':local:' + storage : undefined
const fixture = s3 ? spawn('rclone',['serve','s3',dir + '/store','--addr','127.0.0.1:'+(port+2000),
  '--auth-key','testuser,temporarytestkey'], {stdio:'inherit'}) : null
if (s3) {
  Object.assign(process.env, {
    RCLONE_CONFIG_FIXTURE_TYPE:'s3', RCLONE_CONFIG_FIXTURE_PROVIDER:'Other',
    RCLONE_CONFIG_FIXTURE_ENDPOINT:'http://127.0.0.1:'+(port+2000),
    RCLONE_CONFIG_FIXTURE_ACCESS_KEY_ID:'testuser', RCLONE_CONFIG_FIXTURE_SECRET_ACCESS_KEY:'temporarytestkey',
    RCLONE_CONFIG_FIXTURE_REGION:'us-east-1',
  })
  await new Promise(resolve => setTimeout(resolve, 1000))
}
const server = spawn(process.env.MYSYNC_BIN || join(root,'target/debug/mysync'), [], {
  env: { ...process.env, MYSYNC_ORIGINS:site, MYSYNC_LISTEN:'127.0.0.1:'+port,
    MYSYNC_DATA:join(dir,'db.sqlite'), MYSYNC_REGISTRATION:'open',
    MYSYNC_OBJECTS:remote ? undefined : storage, MYSYNC_OBJECTS_REMOTE:remote },
  stdio:'inherit',
})
const browser = await chromium.launch()
try {
  const page = await (await browser.newContext()).newPage()
  page.setDefaultTimeout(12000)
  page.on('pageerror', e => { throw e })
  // The sign-in form checks registration only once when the server field changes.
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(`${api}/v1/health`)).ok) break
    } catch {}
    if (i >= 100) throw new Error('the server did not start')
    await new Promise(resolve => setTimeout(resolve, 100))
  }
  await page.goto(site+'/notes/')
  await page.getByLabel('Server').fill(api)
  await page.getByLabel('Server').blur()
  const click = name => page.getByRole('button', { name, exact:true }).first().click()
  await click('Create an account')
  await page.getByLabel('Username').fill('davide')
  await page.getByLabel('Password', {exact:true}).fill('correct horse battery')
  await page.getByLabel('Repeat password').fill('correct horse battery')
  await click('Create account')
  await page.getByRole('button',{name:'New note'}).first().waitFor()
  await page.getByRole('link',{name:'Files',exact:true}).click()
  await page.locator('.shell > .sidebar .file-tree').waitFor()
  assert.deepEqual(await page.locator('.sidebar select option').allTextContents(), ['All files', 'Favorites', 'Recycle bin'])
  assert.deepEqual(await page.locator('.uploads button').allTextContents(), ['New folder', 'Upload folder', 'Upload'])
  await page.setViewportSize({width:390,height:844})
  await page.locator('.sidebar nav.apps').waitFor()
  await click('Settings')
  await page.getByRole('link',{name:'Open the account page'}).waitFor()
  await click('Close')
  await click('New folder')
  await page.getByLabel('Name',{exact:true}).fill('Receipts')
  await click('Save')
  await click('Options for Receipts')
  await click('New subfolder')
  await page.getByLabel('Name',{exact:true}).fill('2026')
  await click('Save')
  await click('Options for Receipts')
  await click('Rename or move')
  assert.deepEqual(await page.locator('dialog[open] option').allTextContents(), ['Root'])
  await click('Close')
  await click('Collapse Receipts')
  assert.equal(await page.locator('.file-tree').getByText('2026').count(),0)
  await click('Receipts')
  await click('2026')
  await page.setViewportSize({width:1150,height:750})
  await page.locator('.sidebar footer .status').waitFor()
  const upload = async (button, buffer, name='bill.txt', mimeType='text/plain') => {
    const picker = page.waitForEvent('filechooser')
    await click(button)
    await (await picker).setFiles({name,mimeType,buffer})
    await page.getByText('Upload complete.',{exact:true}).waitFor()
  }
  const original = Buffer.alloc(4194310,65)
  await upload('Upload',original)
  const download = async expected => {
    const saved = page.waitForEvent('download')
    await click('Download')
    const result = readFileSync(await (await saved).path())
    assert.ok(result.equals(expected))
  }
  await download(original)
  await click('Options for Receipts')
  await click('Search in this folder')
  const search = page.getByLabel('Search files',{exact:true})
  await search.fill('bill')
  await page.locator('.file-tree .entry',{hasText:'bill.txt'}).waitFor()
  await search.fill('Receipts')
  assert.equal(await page.locator('.file-tree .entry').count(),0)
  await page.getByRole('checkbox',{name:/Only in/}).uncheck()
  await page.locator('.file-tree .entry',{hasText:'Receipts'}).waitFor()
  await search.fill('')
  await click('Options for Receipts')
  const dates = page.locator('dialog[open] .dates time')
  const created = await dates.first().getAttribute('datetime')
  assert.equal(await dates.last().getAttribute('datetime'),created)
  await click('Rename or move')
  await page.getByLabel('Name',{exact:true}).fill('Archive')
  await click('Save')
  await page.locator('.sidebar .status').click()
  await page.locator('.sidebar .status',{hasText:'All changes saved'}).waitFor()
  await click('Options for Archive')
  await click('Version history')
  const revisions = page.locator('dialog[open] article')
  await revisions.nth(1).waitFor()
  assert.equal(await dates.first().getAttribute('datetime'),created)
  assert.ok(await dates.last().getAttribute('datetime') > created)
  await revisions.last().getByText('Restore').click()
  await page.locator('.file-tree .entry',{hasText:'Receipts'}).waitFor()
  await click('bill.txt')
  await click('Details')
  await upload('Upload new version',Buffer.from('changed'))
  await page.locator('.preview pre',{hasText:'changed'}).waitFor()
  await page.reload()
  await page.locator('.file-tree').getByRole('button',{name:'Receipts',exact:true}).click()
  await page.locator('.file-tree').getByRole('button',{name:'2026',exact:true}).click()
  await click('bill.txt')
  await page.locator('.preview pre',{hasText:'changed'}).waitFor()
  await page.setViewportSize({width:390,height:844})
  await click('‹ Files')
  await click('bill.txt')
  await page.setViewportSize({width:1150,height:750})
  await download(Buffer.from('changed'))
  await click('Details')
  await click('Version history')
  await page.locator('dialog article').last().getByText('Restore').click()
  await download(original)
  await click('Details')
  await click('Keep offline')
  await page.getByText('This version is saved in this browser.').waitFor()
  await page.context().setOffline(true)
  await download(original)
  await page.context().setOffline(false)
  await click('Details')
  await click('Move to bin')
  await page.getByLabel('View',{exact:true}).selectOption('Recycle bin')
  await click('bill.txt')
  await click('Restore')
  await download(original)
  await page.getByRole('link',{name:'Notes',exact:true}).click()
  await page.getByRole('button',{name:'New note'}).first().click()
  await click('Attachments')
  await click('Attach')
  await page.getByRole('button',{name:'Detach'}).waitFor()
  await click('Close')
  const user = join(s3 ? join(dir,'store','objects') : storage,'1')
  const hashes = readdirSync(user)
  assert.equal(hashes.length,3)
  const hash = hashes.find(key => readFileSync(join(user,key)).length > 4194304)
  const path = join(user,hash)
  if (process.env.TEST_BACKUP) {
    const env = { ...process.env, MYSYNC_DATA:join(dir,'db.sqlite'), MYSYNC_OBJECTS:remote ? undefined : storage,
      MYSYNC_OBJECTS_REMOTE:remote, MYSYNC_BIN:server.spawnfile, RCLONE_CRYPT_REMOTE:s3 ? 'fixture:backup' : join(dir,'backup'),
      RCLONE_CRYPT_PASSWORD:execFileSync('rclone',['obscure','local-test-only'], {encoding:'utf8'}).trim() }
    const job = (...args) => execFileSync('python3',[join(root,'server/deploy/files-backup.py'), ...args], {env,encoding:'utf8'})
    job()
    const stamp = job('--audit').trim().split(' ').at(-1)
    job('--restore', stamp, join(dir,'restored'))
    assert.ok(readFileSync(path).equals(readFileSync(join(dir,'restored','objects','1',hash))))
  }
  assert.equal(readFileSync(path).includes(original.subarray(0,100)),false)
  const endpoint = api + '/v1/objects/' + hash
  assert.equal((await fetch(endpoint)).status,401)
  const token = await page.evaluate(() => JSON.parse(localStorage.getItem('mysync.session')).token)
  const headers = {authorization:'Bearer '+token}
  assert.equal((await fetch(endpoint,{headers,method:'POST',body:original.subarray(0,200)})).status,400)
  writeFileSync(path,'corrupt')
  assert.equal((await fetch(endpoint,{headers})).status,500)
  await page.goto(site+'/files/')
  const sample = await browser.newPage()
  await sample.setContent('<h1>Invoice</h1><p style="break-before:page">Receipt</p>')
  await upload('Upload',await sample.pdf(),'invoice.pdf','application/pdf')
  await page.getByLabel('PDF page 1').waitFor()
  await click('Next')
  await page.getByLabel('PDF page 2').waitFor()
  await upload('Upload',await sample.screenshot(),'receipt.png','image/png')
  await page.locator('.preview img').waitFor()
  assert.ok(await page.locator('.preview img').evaluate(async img => {await img.decode();return img.naturalWidth > 0}))
  await sample.close()
  const pack = join(dir,'Travel')
  mkdirSync(join(pack,'Tickets'),{recursive:true})
  writeFileSync(join(pack,'trip.txt'),'itinerary')
  writeFileSync(join(pack,'Tickets','trip.txt'),'ticket')
  await click('Options for Receipts')
  const folderPicker = page.waitForEvent('filechooser')
  await click('Upload folder here')
  await (await folderPicker).setFiles(pack)
  await page.locator('.file-tree .entry',{hasText:'Tickets'}).waitFor()
  await page.locator('.sidebar .status',{hasText:'All changes saved'}).waitFor()
  await page.reload()
  await click('Expand Receipts')
  await click('Expand Travel')
  const folderCount = path => page.getByTitle(path,{exact:true}).locator('.meta').textContent()
  assert.equal(await folderCount('Receipts / Travel'),'2 items')
  assert.equal(await folderCount('Receipts / Travel / Tickets'),'1 item')
  await click('Expand Tickets')
  for (const [path, contents] of [['trip.txt','itinerary'],['Tickets / trip.txt','ticket']]) {
    await page.getByTitle('Receipts / Travel / '+path,{exact:true}).click()
    await page.locator('.preview pre',{hasText:contents}).waitFor()
  }
  await click('Root')
  const drop = join(dir,'Dropped')
  mkdirSync(join(drop,'Empty'),{recursive:true})
  writeFileSync(join(drop,'drag.txt'),'from disk')
  const client = await page.context().newCDPSession(page)
  for (const type of ['dragEnter','dragOver','drop']) {
    await client.send('Input.dispatchDragEvent',{type,x:120,y:300,
      data:{items:[],files:[drop],dragOperationsMask:1}})
  }
  await page.getByTitle('Dropped / Empty',{exact:true}).waitFor({timeout:5000})
  assert.match(await folderCount('Dropped / Empty'),/^0 items( · Pending)?$/)
  await click('drag.txt')
  await page.locator('.preview pre',{hasText:'from disk'}).waitFor()
  const ini = '[display]\ntheme=dark'
  await upload('Upload',Buffer.from(ini),'settings.INI','application/octet-stream')
  await page.locator('.preview pre',{hasText:'theme=dark'}).waitFor()
  assert.equal(await page.locator('.preview pre').textContent(),ini)
  await click('Details')
  await click('Add favorite')
  await click('Options for Receipts')
  await click('Add favorite')
  await page.getByLabel('View',{exact:true}).selectOption('Favorites')
  await click('Options for Receipts')
  await click('Remove favorite')
  await click('settings.INI')
  await click('Details')
  await click('Remove favorite')
  assert.equal(await page.locator('.file-tree .entry').count(),0)

  // The folder upload above put different copies of trip.txt in two directories.
  await page.getByRole('link',{name:'Notes',exact:true}).click()
  await page.getByRole('button',{name:'New note'}).first().click()
  await click('Attachments')
  const picker = page.getByRole('dialog',{name:'Attachments'})
  const find = picker.getByRole('searchbox')
  await find.fill('trip.txt')
  const trips = picker.getByRole('link',{name:/trip\.txt/})
  assert.equal(await trips.count(),2)
  const itinerary = picker.getByRole('listitem').filter({has:page.getByText('Receipts / Travel',{exact:true})})
  const ticket = picker.getByRole('listitem').filter({has:page.getByText('Receipts / Travel / Tickets',{exact:true})})
  const target = await ticket.getByRole('link').getAttribute('href')
  assert.notEqual(target, await itinerary.getByRole('link').getAttribute('href'))
  await find.fill('travel/tickets')
  assert.equal(await trips.count(),1)
  await ticket.getByRole('button',{name:'Attach'}).click()
  await click('Close')
  await click('Attachments')
  await find.fill('trip.txt')
  await itinerary.getByRole('button',{name:'Attach'}).waitFor()
  await ticket.getByRole('button',{name:'Detach'}).click()
  assert.equal(await ticket.getByRole('link').getAttribute('href'),target)
  assert.equal(await picker.getByRole('button',{name:'Attach',exact:true}).count(),2)
  const choose = page.waitForEvent('filechooser')
  await picker.getByRole('button',{name:'Upload'}).click()
  await (await choose).setFiles({name:'trip.txt',mimeType:'text/plain',buffer:Buffer.from('new attachment')})
  const rootCopy = picker.getByRole('listitem').filter({has:page.getByText('Root',{exact:true})})
  await rootCopy.getByRole('button',{name:'Detach'}).waitFor()
  assert.equal(await trips.count(),3)
  await click('Close')

  // Back in Files, the bin: this deletes the Travel folder used above.
  await page.getByRole('link',{name:'Files',exact:true}).click()
  await page.getByRole('button',{name:'Options for Receipts',exact:true}).waitFor()
  if (await page.getByRole('button',{name:'Expand Receipts'}).count()) await click('Expand Receipts')
  const view = page.getByLabel('View',{exact:true})
  const accept = () => page.once('dialog', dialog => dialog.accept())
  // Encrypted chunks the server holds. A file deleted for good gives its own back.
  const chunks = () => {
    try {
      return readdirSync(s3 ? join(dir,'store','objects') : storage, {recursive:true,withFileTypes:true}).filter(e => e.isFile()).length
    } catch { return 0 }
  }
  const stored = async expected => {
    for (let i = 0; chunks() !== expected && i < 100; i++) await new Promise(resolve => setTimeout(resolve, 100))
    assert.equal(chunks(), expected)
  }
  const before = chunks()
  // After a backup copied the database, chunks deleted since are kept for
  // it to fetch: gone for the account, but not from the storage yet.
  const held = !!process.env.TEST_BACKUP
  const trashTravel = async () => {
    await click('Options for Travel')
    accept()
    await click('Move to bin')
    await view.selectOption('Recycle bin')
    await click('Travel')
  }
  await view.selectOption('All files')
  await trashTravel()
  assert.equal(await page.locator('.file-tree .entry').count(),4)
  await click('Restore')
  if (await page.getByRole('button',{name:'Expand Tickets'}).count()) await click('Expand Tickets')
  await page.getByTitle('Receipts / Travel / Tickets / trip.txt',{exact:true}).waitFor()
  await trashTravel()
  page.once('dialog', dialog => dialog.dismiss())
  await click('Delete permanently')
  assert.equal(await page.locator('.file-tree .entry').count(),4)
  await click('Tickets')
  accept()
  await click('Delete permanently')
  assert.equal(await page.locator('.file-tree .entry').count(),2)
  await stored(held ? before : before - 1)
  await search.fill('Travel')
  accept()
  await click('Empty bin')
  await search.fill('')
  assert.equal(await page.locator('.file-tree .entry').count(),0)
  await page.locator('.sidebar .status',{hasText:'All changes saved'}).waitFor()
  if (held) await new Promise(resolve => setTimeout(resolve, 3000))
  await stored(held ? before : before - 2)
  await page.reload()
  await view.selectOption('Recycle bin')
  await page.getByText('Nothing here yet.').waitFor()
  await view.selectOption('All files')
  await click('Expand Receipts')
  await click('Expand 2026')
  await page.getByTitle('Receipts / 2026 / bill.txt',{exact:true}).waitFor()

  // An upload that stops half way leaves nothing on the server: what it
  // sent is removed again, at once where the page is still there, and after
  // the next sync where the page was closed on it.
  const base = chunks()
  const twoChunks = Buffer.alloc(4194310,66)
  // What a backup holds on to is not removed while this runs: see `held`.
  const left = async extra => stored(held ? chunks() : base + extra)
  let posted = 0, refused = true
  // The first chunk of an upload is taken. The second is refused, as when
  // the account is full, or gets no answer at all.
  const second = route => {
    if (route.request().method() !== 'POST' || ++posted < 2) return route.continue()
    if (refused) return route.fulfill({status:507, headers:{'access-control-allow-origin':'*'}, body:''})
  }
  const send = async (button, name) => {
    posted = 0
    const picker = page.waitForEvent('filechooser')
    await button.click()
    await (await picker).setFiles({name, mimeType:'application/octet-stream', buffer:twoChunks})
  }
  const sent = async () => {
    for (let i = 0; posted < 2 && i < 100; i++) await new Promise(resolve => setTimeout(resolve, 100))
    assert.equal(posted, 2)
  }
  const reopen = async () => {
    const leave = dialog => dialog.accept()
    page.on('dialog', leave)
    await page.reload()
    page.off('dialog', leave)
    await page.unroute('**/v1/objects/*', second)
  }
  const full = 'File storage unavailable or damaged (HTTP 507).'
  const uploadButton = page.getByRole('button',{name:'Upload',exact:true}).first()
  await page.route('**/v1/objects/*', second)
  await send(uploadButton, 'full.bin')
  await page.locator('.toast',{hasText:'Upload stopped after 0 files. full.bin · ' + full}).waitFor()
  assert.equal(posted, 2)
  await left(0)
  // The same for a new version of a file, which keeps the version it has.
  await page.getByTitle('Receipts / 2026 / bill.txt',{exact:true}).click()
  await click('Details')
  await send(page.getByRole('button',{name:'Upload new version',exact:true}), 'newer.bin')
  await page.locator('.toast',{hasText:'Upload stopped after 0 files. newer.bin · ' + full}).waitFor()
  await left(0)
  await download(original)
  // The page is closed on an upload. While it runs, nothing of it is removed.
  refused = false
  let had = chunks()
  await send(uploadButton, 'closed.bin')
  await sent()
  await stored(had + 1)
  await page.locator('.sidebar .status').click()
  await new Promise(resolve => setTimeout(resolve, 500))
  assert.equal(chunks(), had + 1)
  await reopen()
  await page.locator('.shell > .sidebar .file-tree').waitFor()
  await left(0)
  assert.equal(await page.getByText(/^(full|newer|closed)\.bin$/).count(), 0)

  // An app that attaches a file sends it itself, and its records are its
  // own: it is that app that has the server remove what it sent.
  await page.getByRole('link',{name:'Notes',exact:true}).click()
  await page.getByRole('button',{name:'New note'}).first().click()
  await click('Attachments')
  const attach = picker.getByRole('button',{name:'Upload'})
  refused = true
  await page.route('**/v1/objects/*', second)
  await send(attach, 'full.bin')
  await picker.getByText(full,{exact:true}).waitFor()
  await left(0)
  refused = false
  had = chunks()
  await send(attach, 'closed.bin')
  await sent()
  await stored(had + 1)
  await reopen()
  await page.getByRole('button',{name:'New note'}).first().waitFor()
  await left(0)

  // Another tab takes the account while a chunk of an upload is on its
  // way. It has the server remove what that upload sent, but only once the
  // first tab has stored all it knew of it, closed what it kept, and has
  // its answer for that chunk: one that arrives after the server was asked
  // would stay there for good.
  await page.goto(site+'/files/')
  await page.locator('.shell > .sidebar .file-tree').waitFor()
  had = chunks()
  let late
  const slow = route => {
    if (route.request().method() !== 'POST' || ++posted < 2) return route.continue()
    late = route
  }
  await page.route('**/v1/objects/*', slow)
  await send(uploadButton, 'taken.bin')
  await sent()
  await stored(had + 1)
  const tab = await page.context().newPage()
  await tab.goto(site+'/files/')
  await tab.locator('.shell > .sidebar .file-tree').waitFor()
  await page.getByText('opened in another tab').waitFor()
  await new Promise(resolve => setTimeout(resolve, 1500))
  assert.equal(chunks(), had + 1)
  await late.continue()
  await left(0)
  assert.equal(await tab.getByText('taken.bin',{exact:true}).count(), 0)

  // Another device deletes a file for good while this one, which has not
  // heard, uploads a new version of it. The new version goes with the
  // file. This device says so, to stay, and does not call the upload
  // complete: whoever uploaded it may be about to throw their copy away.
  // (This device is the tab that has the account now.)
  const here = name => tab.getByRole('button',{name,exact:true}).first().click()
  const bill = tab.getByTitle('Receipts / 2026 / bill.txt',{exact:true})
  if (await tab.getByRole('button',{name:'Expand Receipts'}).count()) await here('Expand Receipts')
  if (await tab.getByRole('button',{name:'Expand 2026'}).count()) await here('Expand 2026')
  await bill.waitFor()
  const other = await browser.newContext({viewport:{width:1150,height:750}})
  const elsewhere = await other.newPage()
  elsewhere.setDefaultTimeout(12000)
  elsewhere.on('pageerror', e => { throw e })
  elsewhere.on('dialog', dialog => dialog.accept())
  await elsewhere.goto(site+'/files/')
  await elsewhere.getByLabel('Server').fill(api)
  await elsewhere.getByLabel('Username').fill('davide')
  await elsewhere.getByLabel('Password',{exact:true}).fill('correct horse battery')
  await elsewhere.getByRole('button',{name:'Sign in',exact:true}).click()
  const there = name => elsewhere.getByRole('button',{name,exact:true}).first().click()
  await there('Expand Receipts')
  await there('Expand 2026')
  // From here this device hears nothing by itself: only a sync that
  // carries a change of its own goes through.
  const own = route => JSON.parse(route.request().postData() || '{}').changes?.length ? route.continue() : route.abort()
  await tab.route('**/v1/sync', own)
  await elsewhere.getByTitle('Receipts / 2026 / bill.txt',{exact:true}).click()
  await there('Details')
  await there('Move to bin')
  await elsewhere.getByLabel('View',{exact:true}).selectOption('Recycle bin')
  await there('bill.txt')
  const deleted = elsewhere.waitForResponse(response => response.url().endsWith('/v1/sync') &&
    /"deleted":true/.test(response.request().postData() || '') && response.ok())
  await there('Delete permanently')
  await deleted
  await bill.click()
  await here('Details')
  const replacement = tab.waitForEvent('filechooser')
  await here('Upload new version')
  await (await replacement).setFiles({name:'bill.txt',mimeType:'text/plain',buffer:Buffer.from('never kept')})
  const lost = tab.locator('dialog[open]',{hasText:'New version not saved'})
  await lost.getByText('“bill.txt” was deleted for good on another device').waitFor()
  await tab.getByText('The new version was not saved.',{exact:true}).waitFor()
  assert.equal(await tab.getByText('Upload complete.',{exact:true}).count(),0)
  await lost.getByRole('button',{name:'Close',exact:true}).click()
  assert.equal(await bill.count(),0)
  await tab.unroute('**/v1/sync', own)
  await other.close()
  console.log('myfiles e2e passed')
} finally {
  await browser.close()
  server.kill()
  fixture?.kill()
  web.close()
  rmSync(dir,{recursive:true,force:true,maxRetries:3})
}
