// End-to-end test of the repositories: the notes app and the repositories
// as two folders of one site, and a real server on an origin of its own, as
// in production. GitHub and GitLab are played by this script: what the
// browser asks them is answered here, and nothing goes out.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/repos-e2e.mjs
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
const reposOrigin = `${site}/repos/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-repos-e2e-'))
const shots = process.env.SHOTS
const binary = process.env.MYSYNC_BIN || join(root, 'target/debug/mysync')

const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm', '.svg': 'image/svg+xml', '.png': 'image/png', '.webmanifest': 'application/manifest+json' }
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

// What the providers hold. A repository is `[owner, name, commit, title,
// hoursAgo, { ci, requests, private, archived, fork }]`, the commit empty
// when there is nothing in it.
const now = Date.now()
const iso = (hoursAgo) => new Date(now - hoursAgo * 3600000).toISOString().replace(/\.\d+Z$/, 'Z')
const github = {
  token: 'github-secret-token',
  login: 'ada',
  repos: [
    ['ada', 'dotfiles', 'f3a91c07aa', 'zsh: a shorter prompt', 30, { private: true }],
    ['ada', 'engine', '7c2d9e41b6', 'Carry the one into the next column', 3, { ci: 'SUCCESS', requests: 2, private: true }],
    ['ada', 'journal', '19be0d44c1', 'December', 50, { private: true }],
    ['ada', 'notes-on-the-engine', 'a64f20e9d3', 'Note G: the Bernoulli numbers', 400, { ci: 'FAILURE' }],
    ['ada', 'old-sketches', '5e1b7730aa', 'Archive', 9000, { archived: true }],
    ['babbage', 'difference-engine', 'c0ffee1234', 'Fix the fourth difference', 26, { ci: 'PENDING', fork: true }],
    ['ada', 'website', '2b8e6a10ff', 'Publish the translation', 120, { ci: 'SUCCESS' }],
  ],
}
const gitlab = {
  token: 'gitlab-secret-token',
  login: 'ada.backup',
  repos: [
    ['backup', 'dotfiles', 'f3a91c07aa', 'zsh: a shorter prompt', 30, { private: true }],
    ['backup', 'engine', '90ab3f5512', 'Tidy the mill', 75, { ci: 'SUCCESS', private: true }],
    ['backup', 'journal', '', '', 0, { private: true }],
    ['backup', 'notes-on-the-engine', 'a64f20e9d3', 'Note G: the Bernoulli numbers', 400, {}],
    ['backup', 'website', '2b8e6a10ff', 'Publish the translation', 120, { requests: 1, private: true }],
    ['backup', 'letters', '77d0a2c9e8', 'To Mr Faraday', 2000, { private: true }],
  ],
}
/** Everything the providers were asked: `{ url, token, after }`. */
const asked = []
// GitHub hands its repositories out a few at a time here, so that the app has to ask for more.
const GITHUB_PAGE = 4
function githubAnswer(after) {
  const from = after ? Number(after) : 0
  const page = github.repos.slice(from, from + GITHUB_PAGE)
  const more = from + GITHUB_PAGE < github.repos.length
  return { data: { viewer: { login: github.login, repositories: {
    pageInfo: { hasNextPage: more, endCursor: more ? String(from + GITHUB_PAGE) : null },
    nodes: page.map(([owner, name, commit, title, hours, more = {}]) => ({
      name, nameWithOwner: `${owner}/${name}`, url: `https://github.com/${owner}/${name}`,
      isPrivate: !!more.private, isFork: !!more.fork, isArchived: !!more.archived, pushedAt: iso(hours),
      defaultBranchRef: commit ? { name: 'main', target: { oid: commit.padEnd(40, '0'), committedDate: iso(hours), messageHeadline: title, statusCheckRollup: more.ci ? { state: more.ci } : null } } : null,
      pullRequests: { totalCount: more.requests || 0 },
    })),
  } } } }
}
function gitlabAnswer(held) {
  return { data: { currentUser: { username: held.login }, projects: {
    pageInfo: { hasNextPage: false, endCursor: 'end' },
    nodes: held.repos.map(([owner, name, commit, title, hours, more = {}]) => ({
      path: name, fullPath: `${owner}/${name}`, webUrl: `https://gitlab.com/${owner}/${name}`,
      visibility: more.private ? 'private' : 'public', archived: !!more.archived, lastActivityAt: iso(hours),
      mergeRequests: { count: more.requests || 0 },
      repository: commit
        ? { rootRef: 'main', tree: { lastCommit: { sha: commit.padEnd(40, '0'), committedDate: iso(hours), title, pipelines: { nodes: more.ci ? [{ status: more.ci }] : [] } } } }
        : { rootRef: null, tree: null },
    })),
  } } }
}
// A GitLab of one's own, with one repository.
const home = { token: 'home-secret-token', login: 'ada', repos: [['ada', 'engine', '7c2d9e41b6', 'Carry the one into the next column', 3, {}]] }
/** Set to make GitHub fail, as when too much is asked. */
let githubDown = false
/** Set to a promise to make GitHub wait with its second page until it settles. */
let githubGate = null
async function provider(route) {
  const request = route.request()
  const url = request.url()
  const cors = { 'access-control-allow-origin': '*', 'content-type': 'application/json' }
  if (request.method() !== 'POST') return route.fulfill({ status: 405, headers: cors, body: '{}' })
  const token = (request.headers().authorization || '').replace(/^Bearer /, '')
  const { query, variables } = request.postDataJSON()
  asked.push({ url, token, after: variables.after })
  const answer = (status, body) => route.fulfill({ status, headers: cors, body: JSON.stringify(body) })
  if (url === 'https://api.github.com/graphql') {
    assert.ok(query.includes('viewer'), 'GitHub is asked in its own words')
    if (githubDown) return answer(403, { message: 'You have exceeded a secondary rate limit.' })
    if (token !== github.token) return answer(401, { message: 'Bad credentials' })
    if (variables.after) await githubGate
    return answer(200, githubAnswer(variables.after))
  }
  const held = url === 'https://gitlab.com/api/graphql' ? gitlab : url === 'https://git.example.org/api/graphql' ? home : null
  if (!held) return answer(404, {})
  assert.ok(query.includes('projects'), 'GitLab is asked in its own words')
  if (token !== held.token) return answer(401, { message: '401 Unauthorized' })
  return answer(200, gitlabAnswer(held))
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
async function device(name, origin, viewport = { width: 1100, height: 700 }) {
  const context = await browser.newContext({ viewport })
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: site })
  // Nothing but the site and its server is reached for real.
  await context.route((url) => url.origin !== site && url.origin !== api, provider)
  const page = await context.newPage()
  page.on('pageerror', (error) => { throw new Error(`${name}: ${error.message}`) })
  page.on('console', (m) => m.type() === 'error' && !/Failed to load resource/.test(m.text()) && console.error(`${name} console:`, m.text()))
  page.on('dialog', (dialog) => dialog.accept())
  await page.goto(origin)
  return { context, page }
}
const signIn = async (page) => {
  await page.getByLabel('Server').fill(api)
  await page.getByLabel('Username').fill('davide')
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await page.locator('.shell').waitFor()
}
// Waits until the server has everything this device changed.
const saved = async (page, app = 'myrepos', store = 'repos') => {
  await page.evaluate(async ([app, store]) => {
    const records = window[app][store]
    for (let i = 0; i < 100 && (records.unsent || records.syncing); i++) {
      await records.syncNow()
      await new Promise((r) => setTimeout(r, 50))
    }
    if (records.unsent) throw new Error('changes were not sent')
  }, [app, store])
}
const sync = (page) => page.evaluate(() => window.myrepos.repos.syncNow())
const shot = async (page, name) => shots && page.screenshot({ path: join(shots, `repos-${name}.png`) })
const field = (page, name) => page.locator(`dialog form [name=${name}]`)
const save = (page) => page.getByRole('button', { name: 'Save', exact: true }).click()
/** The repositories on the screen: `{ name: 'what is said of it' }`. */
const shown = (page) => page.locator('.repo').evaluateAll((rows) => Object.fromEntries(rows.map((row) => [row.querySelector('h3').textContent, row.querySelector('.state')?.textContent ?? ''])))
/** The copies of one repository: `[[account, mark, ...], ...]`. */
const copies = (page, name) => page.locator('.repo', { has: page.locator('h3', { hasText: new RegExp(`^${name}$`) }) }).locator('.copy')
  .evaluateAll((lines) => lines.map((line) => [line.querySelector('.where').textContent, ...[...line.querySelectorAll('.mark')].map((mark) => mark.textContent)]))
const counts = (page) => page.locator('.filters li').evaluateAll((items) => Object.fromEntries(items.map((item) => [item.querySelector('.title').firstChild.textContent, Number(item.querySelector('.count').textContent)])))
const accounts = (page) => page.locator('.accounts .title').allInnerTexts()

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
  await notes.page.keyboard.type('a note, not a repository')
  await saved(notes.page, 'mysync', 'notes')
  assert.equal(await notes.page.locator('nav.apps a', { hasText: 'Repos' }).getAttribute('href'), '../repos/')

  // The repositories sign in to the same account; there is nothing yet.
  const a = await device('A', reposOrigin)
  await signIn(a.page)
  await a.page.getByRole('heading', { name: 'No accounts yet' }).waitFor()
  assert.equal(await a.page.locator('nav.apps a[aria-current]').innerText(), 'Repos')
  await shot(a.page, '1-empty')

  // An account needs a token; one GitHub does not know is said to be refused.
  await a.page.getByRole('button', { name: 'Add account' }).first().click()
  assert.equal(await field(a.page, 'provider').inputValue(), 'github')
  assert.ok((await a.page.locator('dialog .hint').innerText()).includes('fine-grained token'))
  await save(a.page)
  await a.page.locator('dialog .message', { hasText: 'An account needs a token' }).waitFor()
  await field(a.page, 'token').fill('a-wrong-token')
  await save(a.page)
  await a.page.locator('.banner', { hasText: 'GitHub could not be read. GitHub did not accept the token; it may have expired. It says: Bad credentials.' }).waitFor()
  assert.deepEqual(await accounts(a.page), ['GitHub'])
  assert.deepEqual(asked.at(-1), { url: 'https://api.github.com/graphql', token: 'a-wrong-token', after: null })

  // With the right token its repositories are listed, all of them though
  // GitHub hands them out a few at a time. With one account there is
  // nothing to compare them with.
  await a.page.locator('.banner').getByRole('button', { name: 'Edit the account' }).click()
  assert.equal(await field(a.page, 'token').inputValue(), '', 'a token is never shown again')
  await field(a.page, 'token').fill(github.token)
  await save(a.page)
  await eventually(async () => assert.equal(await a.page.locator('.repo').count(), github.repos.length), 'the repositories of GitHub are listed')
  assert.ok(await a.page.locator('.banner').isHidden())
  assert.deepEqual(asked.slice(-2).map((ask) => ask.after), [null, '4'])
  assert.ok(Object.values(await shown(a.page)).every((text) => text === ''), 'one account alone says nothing of copies')
  assert.equal(await a.page.locator('.accounts li .meta').nth(1).innerText(), '7 repositories · ada')
  assert.equal(await a.page.locator('.repo a', { hasText: 'ada/engine' }).getAttribute('href'), 'https://github.com/ada/engine')

  // A second account, with GitLab: the repositories are matched by name,
  // whoever owns them, and each says how its copies compare.
  await a.page.getByRole('button', { name: 'Add account' }).click()
  await field(a.page, 'provider').selectOption('gitlab')
  assert.ok((await a.page.locator('dialog .hint').innerText()).includes('read_api'))
  await field(a.page, 'token').fill(gitlab.token)
  await shot(a.page, '2-add-account')
  await save(a.page)
  await eventually(async () => assert.deepEqual(await shown(a.page), {
    'difference-engine': 'Not on GitLab',
    dotfiles: 'Same on both',
    engine: 'GitLab is behind',
    journal: 'GitLab is behind',
    letters: 'Not on GitHub',
    'notes-on-the-engine': 'Same on both',
    'old-sketches': 'Not on GitLab',
    website: 'Same on both',
  }), 'the copies are compared')
  assert.deepEqual(await accounts(a.page), ['GitHub', 'GitLab'])
  assert.deepEqual(await copies(a.page, 'engine'), [['GitHub', 'Newest', 'Checks passed'], ['GitLab', 'Behind', 'Checks passed']])
  assert.deepEqual(await copies(a.page, 'journal'), [['GitHub', 'Newest'], ['GitLab', 'Empty']])
  assert.deepEqual(await copies(a.page, 'letters'), [['GitLab'], ['GitHub', 'Missing']])
  assert.deepEqual(await copies(a.page, 'notes-on-the-engine'), [['GitHub', 'Checks failed'], ['GitLab']])
  assert.deepEqual(await copies(a.page, 'difference-engine'), [['GitHub', 'Checks running'], ['GitLab', 'Missing']])
  const engine = await a.page.locator('.repo', { has: a.page.locator('h3', { hasText: /^engine$/ }) }).innerText()
  for (const text of ['ada/engine', 'backup/engine', '7c2d9e4', 'Carry the one into the next column', '90ab3f5', 'Tidy the mill', 'committed 3 hours ago', 'committed 3 days ago', '2 pull requests open', 'private']) {
    assert.ok(engine.includes(text), `the repository shows ${text}`)
  }
  assert.ok((await a.page.locator('.repo', { hasText: 'website' }).innerText()).includes('1 merge request open'))
  assert.deepEqual(await counts(a.page), { 'All repositories': 8, 'Out of date': 2, 'Missing a copy': 3, 'Up to date': 3, 'Checks failing': 1, 'With open requests': 2 })
  await saved(a.page)
  await a.page.locator('.status', { hasText: 'All changes saved' }).waitFor()
  await shot(a.page, '3-overview')

  // A copy that is behind can be brought up to date: the page cannot do it
  // itself, and gives the line for a terminal, with no token in it.
  await a.page.locator('.repo', { has: a.page.locator('h3', { hasText: /^engine$/ }) }).getByRole('button', { name: 'Bring up to date…' }).click()
  const bring = a.page.locator('dialog.bring')
  const line = "dir=$(mktemp -d) && git clone --bare --single-branch --branch 'main' 'https://github.com/ada/engine.git' \"$dir\" && git -C \"$dir\" push 'https://gitlab.com/backup/engine.git' 'refs/heads/main:refs/heads/main' 'refs/tags/*:refs/tags/*'; rm -rf \"$dir\""
  assert.equal(await bring.locator('.command').innerText(), line)
  assert.ok((await bring.locator('.what').innerText()).includes('backup/engine at GitLab up to date with GitHub'))
  assert.ok(!(await bring.innerText()).includes('secret'))
  await shot(a.page, '3b-bring-up-to-date')
  // The other way round is a choice away: choosing the same copy on both
  // sides swaps them.
  await bring.getByLabel('From').selectOption({ label: 'GitLab · backup/engine' })
  assert.equal(await bring.getByLabel('To').evaluate((select) => select.selectedOptions[0].label), 'GitHub · ada/engine')
  assert.ok((await bring.locator('.command').innerText()).includes("'https://gitlab.com/backup/engine.git' \"$dir\" && git -C \"$dir\" push 'https://github.com/ada/engine.git'"))
  await bring.getByLabel('To').selectOption({ label: 'GitLab · backup/engine' })
  await bring.getByRole('button', { name: 'Copy command' }).click()
  await a.page.getByText('The command is copied. Paste it into a terminal.').waitFor()
  assert.equal(await a.page.evaluate(() => navigator.clipboard.readText()), line)
  assert.equal(await bring.count(), 0)
  // Copies that are the same, or alone, have nothing to bring.
  assert.equal(await a.page.getByRole('button', { name: 'Bring up to date…' }).count(), 2)

  // The list narrows to what is out of date, and to what is searched for.
  await a.page.locator('.filters button', { hasText: 'Out of date' }).click()
  assert.deepEqual(Object.keys(await shown(a.page)), ['engine', 'journal'])
  await a.page.locator('.filters button', { hasText: 'Missing a copy' }).click()
  assert.deepEqual(Object.keys(await shown(a.page)), ['difference-engine', 'letters', 'old-sketches'])
  await a.page.getByLabel('Search repositories').fill('babbage')
  assert.deepEqual(Object.keys(await shown(a.page)), ['difference-engine'])
  await a.page.getByLabel('Search repositories').fill('nothing like it')
  await a.page.getByText('No repository matches.').waitFor()
  await a.page.getByLabel('Search repositories').fill('')
  await a.page.locator('.filters button', { hasText: 'All repositories' }).click()

  // The tokens are stored sealed: nothing this browser keeps, and nothing
  // the mysync server was sent, has one in the clear.
  await saved(a.page)
  const kept = await a.page.evaluate(async () => {
    const all = []
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise((done) => { const open = indexedDB.open(name); open.onsuccess = () => done(open.result) })
      const store = db.transaction('records').objectStore('records')
      all.push(await new Promise((done) => { const read = store.getAll(); read.onsuccess = () => done(JSON.stringify(read.result)) }))
      db.close()
    }
    return all.join('\n') + JSON.stringify(Object.entries(localStorage).filter(([key]) => key !== 'mysync.session'))
  })
  assert.ok(kept.length > 500 && !kept.includes(github.token) && !kept.includes(gitlab.token), 'no token is kept in the clear')
  assert.ok(kept.includes('mysync.repos.cache') && !kept.includes('difference-engine') && !kept.includes('Carry the one'), 'what the providers said is kept sealed')

  // Opened again, the app shows at once what it read the last time, and
  // asks nobody: that was a moment ago.
  const before = asked.length
  githubDown = true
  await a.page.reload()
  await eventually(async () => assert.equal((await shown(a.page)).engine, 'GitLab is behind'), 'the list is there from what was kept')
  assert.equal(Object.keys(await shown(a.page)).length, 8)
  assert.equal(await a.page.locator('.accounts li .meta').nth(1).innerText(), '7 repositories · ada')
  await sync(a.page)
  assert.equal(asked.length, before, 'nothing is asked again so soon')
  assert.ok(await a.page.locator('.banner').isHidden())
  githubDown = false
  assert.ok(!JSON.stringify(await a.page.evaluate(() => window.myrepos.repos.accounts())).includes('secret'), 'the app is not handed a token back')
  assert.ok(asked.every((ask) => !ask.url.startsWith(api)) && asked.some((ask) => ask.token === gitlab.token && ask.url === 'https://gitlab.com/api/graphql'), 'each token goes to its own provider only')

  // The backup catches up: asked again, the copies are the same.
  gitlab.repos[1] = ['backup', 'engine', '7c2d9e41b6', 'Carry the one into the next column', 3, { ci: 'SUCCESS', private: true }]
  await a.page.getByRole('button', { name: 'Refresh' }).click()
  await eventually(async () => assert.equal((await shown(a.page)).engine, 'Same on both'), 'the copy is up to date after a refresh')
  assert.deepEqual(await copies(a.page, 'engine'), [['GitHub', 'Checks passed'], ['GitLab', 'Checks passed']])

  // A provider that fails keeps what it showed before, and says why.
  githubDown = true
  await a.page.getByRole('button', { name: 'Refresh' }).click()
  await a.page.locator('.banner', { hasText: 'GitHub refused: the token may not allow this, or too much was asked in a short time. It says: You have exceeded a secondary rate limit.' }).waitFor()
  assert.equal((await shown(a.page)).engine, 'Same on both')
  githubDown = false
  await a.page.getByRole('button', { name: 'Refresh' }).click()
  await eventually(async () => assert.ok(await a.page.locator('.banner').isHidden()), 'the notice goes when GitHub answers again')

  // The notes app, synced, still has one note and nothing else to show.
  await notes.page.evaluate(() => window.mysync.notes.syncNow())
  await eventually(async () => assert.equal(await notes.page.evaluate(() => JSON.parse(window.mysync.notes.replica.repo_accounts()).length), 2), 'the accounts reach the notes app’s replica')
  assert.equal(await notes.page.locator('.notes .title').count(), 1)

  // A second device gets the accounts with their tokens, and reads the
  // repositories itself.
  // While an account is still being read, what has come shows already,
  // and nothing is said to be missing from it.
  let release
  githubGate = new Promise((done) => { release = done })
  const b = await device('B', reposOrigin)
  await signIn(b.page)
  await eventually(async () => assert.equal((await shown(b.page)).engine, 'Same on both'), 'what has come is shown')
  await b.page.locator('.accounts li', { hasText: 'Reading… 4 so far' }).waitFor()
  assert.deepEqual([(await shown(b.page)).website, (await shown(b.page)).letters, (await shown(b.page)).journal], ['', '', 'GitLab is behind'])
  assert.deepEqual(await copies(b.page, 'website'), [['GitLab']])
  release()
  githubGate = null
  await eventually(async () => assert.equal((await shown(b.page)).website, 'Same on both'), 'the second device shows the repositories')
  assert.equal((await shown(b.page)).letters, 'Not on GitHub')
  assert.deepEqual(await accounts(b.page), ['GitHub', 'GitLab'])

  // It adds a GitLab of its own: a third account, where most have no copy.
  // Two accounts cannot have one name.
  await b.page.getByRole('button', { name: 'Add account' }).click()
  await field(b.page, 'provider').selectOption('gitlab')
  await field(b.page, 'host').fill('https://Git.Example.org/ada')
  await field(b.page, 'token').fill(home.token)
  await save(b.page)
  await b.page.locator('dialog .message', { hasText: 'There is an account called “GitLab” already; give this one a name of its own.' }).waitFor()
  await field(b.page, 'name').fill('Home')
  await save(b.page)
  await eventually(async () => assert.equal((await shown(b.page)).engine, 'Same everywhere'), 'three copies are compared')
  assert.equal((await shown(b.page)).dotfiles, 'Not on Home')
  assert.equal((await shown(b.page)).letters, 'Not on GitHub and Home')
  assert.equal(asked.at(-1).url, 'https://git.example.org/api/graphql')
  await saved(b.page)
  await eventually(async () => assert.equal(await b.page.locator('.accounts li', { hasText: 'Home' }).locator('.meta').first().innerText(), 'GitLab · git.example.org'), 'the account says where it is')
  await sync(a.page)
  await eventually(async () => assert.equal((await shown(a.page)).engine, 'Same everywhere'), 'the new account reaches the first device')

  // Renamed on one device, it is renamed on the other, and its token stays.
  await a.page.getByRole('button', { name: 'Edit the account GitLab' }).click()
  await field(a.page, 'name').fill('Backup')
  await save(a.page)
  await eventually(async () => assert.equal((await shown(a.page)).letters, 'Not on GitHub and Home'), 'the row follows')
  assert.deepEqual(await accounts(a.page), ['Backup', 'GitHub', 'Home'])
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.deepEqual(await accounts(b.page), ['Backup', 'GitHub', 'Home']), 'the name reaches the second device')
  await eventually(async () => assert.equal((await shown(b.page)).journal, 'Backup is behind; not on Home'), 'and the repositories with it')

  // Removed, an account takes its repositories with it, on every device.
  await b.page.getByRole('button', { name: 'Edit the account Home' }).click()
  await b.page.getByRole('button', { name: 'Remove' }).click()
  await b.page.getByText('“Home” is removed.').waitFor()
  assert.equal((await shown(b.page)).engine, 'Same on both')
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.deepEqual(await accounts(a.page), ['Backup', 'GitHub']), 'the account goes from the first device')
  assert.equal((await shown(a.page)).engine, 'Same on both')

  // On a phone the list fills the screen, and the accounts are a step back.
  const phone = await device('phone', reposOrigin, { width: 390, height: 780 })
  await signIn(phone.page)
  await eventually(async () => assert.equal((await shown(phone.page)).engine, 'Same on both'), 'the phone shows the repositories')
  assert.ok(await phone.page.locator('.sidebar').isHidden())
  await shot(phone.page, '4-phone')
  await phone.page.getByRole('button', { name: 'Filters and accounts' }).click()
  await phone.page.locator('.filters button', { hasText: 'Out of date' }).click()
  assert.deepEqual(Object.keys(await shown(phone.page)), ['journal'])
  await phone.context.close()

  // Installable: the page names a manifest, and the manifest an icon.
  const manifest = await (await fetch(`${reposOrigin}manifest.webmanifest`)).json()
  assert.equal(manifest.name, 'myrepos')
  assert.equal((await fetch(`${reposOrigin}${manifest.icons[1].src}`)).status, 200)

  // The account page says when the repositories last synced, and signing
  // out there leaves nothing of the account's data in the browser.
  const leaving = await b.context.newPage()
  await leaving.goto(`${site}/account/`)
  await leaving.getByRole('button', { name: 'Sign out', exact: true }).waitFor()
  assert.ok((await leaving.locator('main.account').innerText()).includes('Repos'), 'the account page knows the repositories')
  await leaving.getByRole('button', { name: 'Sign out', exact: true }).click()
  await leaving.close()
  await b.page.getByRole('button', { name: 'Sign in' }).waitFor()
  await eventually(async () => assert.deepEqual(await b.page.evaluate(async () => [(await indexedDB.databases()).length, Object.keys(JSON.parse(localStorage.getItem('mysync.session'))).sort(), localStorage.getItem('mysync.repos.cache')]), [0, ['server', 'username'], null]), 'nothing of the account is left')

  console.log('repos e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  web.close()
  rmSync(dir, { recursive: true, force: true })
}
