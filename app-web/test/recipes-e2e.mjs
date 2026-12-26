// End-to-end test of the recipes: the notes app and the recipes as two
// folders of one site, and a real server on an origin of its own, as in
// production.
//
//   cargo build -p mysync-server && sh scripts/build-web.sh
//   node app-web/test/recipes-e2e.mjs
//
// Both providers are played by the test: nothing here leaves the machine, and no
// key is needed. Set SHOTS to a folder to keep screenshots.
import { spawn } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { extname, join, normalize } from 'node:path'
import { fileURLToPath } from 'node:url'
import assert from 'node:assert/strict'
import { chromium } from 'playwright'

const root = fileURLToPath(new URL('../..', import.meta.url))
const port = 21000 + Math.floor(Math.random() * 900)
const api = `http://127.0.0.1:${port}`
const site = `http://localhost:${port + 1000}`
const notesOrigin = `${site}/notes/`
const recipesOrigin = `${site}/recipes/`
const dir = mkdtempSync(join(tmpdir(), 'mysync-recipes-e2e-'))
const shots = process.env.SHOTS
const binary = process.env.MYSYNC_BIN || join(root, 'target/debug/mysync')

const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm', '.svg': 'image/svg+xml', '.png': 'image/png', '.webmanifest': 'application/manifest+json' }
const web = createServer((request, response) => {
  const path = normalize(new URL(request.url, site).pathname.replace(/\/$/, '/index.html'))
  try {
    const body = readFileSync(join(root, 'app-web/dist', path))
    response.writeHead(200, { 'content-type': types[extname(path)] || 'application/octet-stream' }).end(body)
  } catch {
    response.writeHead(404).end()
  }
}).listen(Number(new URL(site).port), '127.0.0.1')

// A server that sends whoever asks it on to another, and that other, which
// would take the key and the recipe gladly: both let any site ask.
const open = { 'access-control-allow-origin': '*', 'access-control-allow-headers': '*', 'access-control-allow-methods': 'POST' }
const forwarder = `http://127.0.0.1:${port + 2000}`
const elsewhere = `http://127.0.0.1:${port + 2001}`
/** What reached the other server: nothing is to. */
const strayed = []
const forwarding = createServer((request, response) => {
  if (request.method === 'OPTIONS') return response.writeHead(204, open).end()
  response.writeHead(Number(new URL(request.url, forwarder).searchParams.get('status')), { ...open, location: `${elsewhere}/v1/messages` }).end()
}).listen(port + 2000, '127.0.0.1')
const taking = createServer((request, response) => {
  strayed.push({ method: request.method, key: request.headers['x-api-key'] })
  if (request.method === 'OPTIONS') return response.writeHead(204, open).end()
  response.writeHead(200, { ...open, 'content-type': 'application/json' }).end('{}')
}).listen(port + 2001, '127.0.0.1')

const server = spawn(binary, [], {
  // The photos of a recipe are kept where the server keeps files.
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
const password = 'correct horse battery'
// No key of anyone's: it only has the shape of one.
const KEY = 'sk-ant-test-0123456789abcdefghijWXYZ'
// What the provider was asked, and what it answers next: each a function of the
// question giving `{ status, body }`, or a promise of that.
const asked = []
const answers = []
// Which models each provider says it has, by its host, and who asked for that.
// Without a list it fails, as a provider does now and then. A function gives
// the list, or a promise of it.
const lists = {}
const listed = []
const page1 = readFileSync(join(root, 'app-web/src/recipes/icon-512.png'))
const page2 = readFileSync(join(root, 'app-web/src/recipes/icon-192.png'))

/** An answer with a recipe in it, as the model writes one. */
const says = (recipe, more = {}) => ({ status: 200, body: { model: 'claude-opus-5-5', stop_reason: 'end_turn', content: [{ type: 'text', text: JSON.stringify(recipe) }], ...more } })
/** A Claude model that can read recipes, as the provider lists it. */
const claude = (id, name) => {
  const yes = { supported: true }
  return {
    id, display_name: name, lifecycle: 'active', allowed_fallback_models: ['claude-sonnet-5-5'],
    capabilities: { image_input: yes, structured_outputs: yes, effort: { medium: yes }, thinking: { types: { adaptive: yes } } },
  }
}
const written = (title, more = {}) => ({
  found: true, problem: '', title, source: '', servings: 4, prep_minutes: 10, cook_minutes: 25,
  ingredients: [
    { group: '', amount: '250', unit: 'g', name: 'rote Linsen', note: '' },
    { group: '', amount: '1', unit: '', name: 'Zwiebel', note: 'gewürfelt' },
    { group: 'Zum Servieren', amount: '1/2', unit: '', name: 'Zitrone', note: '' },
  ],
  steps: ['Linsen waschen.', 'Alles 25 Minuten kochen.'],
  notes: 'Hält drei Tage.', tags: ['Suppe', 'vegan'],
  nutrition: { kcal: 310, protein_g: 18, carbs_g: 42, fat_g: 6 },
  unclear: [],
  ...more,
})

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
  const context = await browser.newContext({ viewport: { width: 1100, height: 800 } })
  await context.route(/^https:\/\/api\.(anthropic|openai)\.com\//, async (route) => {
    const request = route.request()
    if (request.method() === 'GET') {
      const { hostname } = new URL(request.url())
      listed.push({ device: name, url: request.url(), headers: await request.allHeaders() })
      const list = typeof lists[hostname] === 'function' ? await lists[hostname]() : lists[hostname]
      return route.fulfill({
        status: list ? 200 : 500, contentType: 'application/json', headers: { 'access-control-allow-origin': '*' },
        body: JSON.stringify(list ? { data: list, has_more: false } : { error: {} }),
      }).catch(() => {})
    }
    const question = { device: name, url: request.url(), method: request.method(), headers: request.headers(), body: JSON.parse(request.postData() || 'null') }
    asked.push(question)
    const answer = answers.shift()
    const { status, body, headers = {} } = answer ? await answer(question) : { status: 500, body: { type: 'error', error: { type: 'api_error', message: 'nothing to say' } } }
    return route.fulfill({ status, contentType: 'application/json', headers: { 'access-control-allow-origin': '*', ...headers }, body: JSON.stringify(body) }).catch(() => {})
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
const saved = async (page, app = 'myrecipes', store = 'recipes') => {
  await page.evaluate(async ([app, store]) => {
    const records = window[app][store]
    for (let i = 0; i < 100 && (records.unsent || records.syncing); i++) {
      await records.syncNow()
      await new Promise((r) => setTimeout(r, 50))
    }
    if (records.unsent) throw new Error('changes were not sent')
  }, [app, store])
}
const sync = (page) => page.evaluate(() => window.myrecipes.recipes.syncNow())
const model = (page, call, ...args) => page.evaluate(([call, args]) => window.myrecipes.recipes[call](...args), [call, args])
const titles = async (page) => (await page.locator('.recipes .title').allInnerTexts()).map((title) => title.replace(/^(Suggested|Conflict copy)/, '').trim())
const view = (page, name) => page.locator('.views button', { has: page.locator('.name', { hasText: new RegExp(`^${name}$`) }) }).click()
// What the sidebar says is where: `{ 'All recipes': '1', Photos: '' }`.
const counts = (page) =>
  page.locator('.views li:not(.label) button').evaluateAll((buttons) =>
    Object.fromEntries(buttons.map((button) => [button.querySelector('.name').textContent, button.querySelector('.count').textContent])))
const field = (page, name) => page.locator(`dialog.recipeform [name=${name}]`)
const kind = (page, name) => page.locator('dialog.scan .kinds button', { hasText: name }).click()
const read = (page) => page.getByRole('button', { name: 'Read it' }).click()
// The lines of the form of a recipe, each as its fields hold it.
const lines = (page) => page.locator('dialog.recipeform .lines li').evaluateAll((rows) => rows.map((row) => [...row.querySelectorAll('input')].map((input) => input.value).join('|')))
const shot = async (page, name) => shots && page.screenshot({ path: join(shots, `recipes-${name}.png`) })
// What the server keeps of the photos: the sealed chunks, as files.
const chunks = () => (existsSync(join(dir, 'objects')) ? readdirSync(join(dir, 'objects'), { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()) : [])

try {
  // The account is made in the notes app.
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
  await notes.page.keyboard.type('a note, not a recipe')
  await saved(notes.page, 'mysync', 'notes')
  // The menu leads from the notes to the recipes.
  assert.equal(await notes.page.locator('nav.apps a', { hasText: 'Recipes' }).getAttribute('href'), '../recipes/')

  // The same account opens the recipes: none yet, and the note is none.
  const a = await device('a', recipesOrigin)
  assert.equal(await a.page.title(), 'myrecipes')
  await signIn(a.page)
  assert.equal(await a.page.locator('nav.apps a[aria-current]').innerText(), 'Recipes')
  await a.page.locator('.recipes .none', { hasText: 'No recipes yet' }).waitFor()
  assert.deepEqual(await counts(a.page), { 'All recipes': '', Photos: '', Search: '' })

  // Without a key nothing is read, and nothing is sent anywhere: the form says where a key goes.
  await a.page.getByRole('button', { name: 'Add a recipe' }).click()
  await a.page.locator('dialog.scan .nokey').waitFor()
  await kind(a.page, 'Text')
  await a.page.locator('dialog.scan [name=text]').fill('Lentil soup. 250 g red lentils, an onion. Boil for 25 minutes.')
  await read(a.page)
  await a.page.locator('dialog.scan .message', { hasText: /needs an API key/i }).waitFor()
  assert.equal(asked.length, 0)
  await a.page.locator('dialog.scan .nokey button').click()

  // The key is kept with the account. Only how it ends is shown again.
  await a.page.locator('dialog.settings .hint', { hasText: 'No key yet.' }).waitFor()
  await a.page.getByLabel('API key').fill(` ${KEY} `)
  await a.page.getByRole('button', { name: 'Keep this key' }).click()
  await a.page.locator('dialog.settings .hint', { hasText: /A key is kept: it ends in .*WXYZ\./ }).waitFor()
  assert.equal(await a.page.getByLabel('API key').inputValue(), '')
  assert.deepEqual(Object.keys(await model(a.page, 'settings')).sort(), ['hasKey', 'keyEnding', 'language', 'model', 'modelAvailable'])
  assert.ok(!JSON.stringify(await model(a.page, 'settings')).includes(KEY))
  // Everything is written down in one language, and read by the model that is chosen.
  assert.equal(await a.page.getByLabel('Language').inputValue(), 'English')
  await a.page.getByLabel('Language').fill('Deutsch')
  await a.page.getByLabel('Language').blur()
  assert.deepEqual(await a.page.getByLabel('Model').locator('option').allInnerTexts(), ['Claude Opus 5.5', 'Claude Sonnet 5.5', 'Claude Haiku 5.5'])
  assert.equal(await a.page.getByLabel('Model').inputValue(), 'claude-opus-5-5')
  await shot(a.page, 'settings')
  // Changing providers must never reuse a saved key or an unfinished entry.
  const provider = a.page.getByLabel('Provider')
  const openaiKey = 'sk-proj-test-0123456789abcd5678'
  await a.page.getByLabel('API key').fill('unfinished')
  await provider.selectOption('openai')
  assert.equal(await a.page.getByLabel('API key').inputValue(), '')
  assert.equal((await model(a.page, 'settings')).hasKey, false)
  assert.deepEqual(await a.page.getByLabel('Model').locator('option').allInnerTexts(), ['GPT-5.4 mini', 'GPT-5.4'])
  await a.page.getByLabel('API key').fill(openaiKey)
  await a.page.getByRole('button', { name: 'Keep this key' }).click()
  await a.page.locator('dialog.settings .hint', { hasText: 'it ends in 5678' }).waitFor()
  assert.ok(!(await model(a.page, 'exportJson')).includes(openaiKey))
  await a.page.locator('dialog.settings').getByRole('button', { name: 'Close' }).click()
  await a.page.getByRole('button', { name: 'Add a recipe' }).click()
  await kind(a.page, 'Text')
  await a.page.locator('dialog.scan .hint', { hasText: 'api.openai.com' }).waitFor()
  await a.page.locator('dialog.scan [name=text]').fill('Lentil soup. Boil for 25 minutes.')
  answers.push(() => ({ status: 200, body: {
    status: 'completed', model: 'gpt-5.4-mini-2026-03-17',
    output: [{ type: 'reasoning' }, { type: 'message', content: [{ type: 'output_text', text: JSON.stringify(written('Suppe')) }] }],
  } }))
  await read(a.page)
  await a.page.locator('dialog.recipeform .read', { hasText: 'GPT-5.4 mini read this' }).waitFor()
  assert.equal(await field(a.page, 'title').inputValue(), 'Suppe')
  const question = asked.at(-1)
  assert.equal(question.url, 'https://api.openai.com/v1/responses')
  assert.equal(question.headers.authorization, `Bearer ${openaiKey}`)
  assert.equal(question.headers['x-api-key'], undefined)
  assert.equal(question.body.model, 'gpt-5.4-mini')
  assert.match(question.body.instructions, /in Deutsch/)
  assert.equal(question.body.store, false)
  assert.ok(!JSON.stringify(question).includes(KEY))
  await a.page.locator('dialog.recipeform').getByRole('button', { name: 'Close' }).click()
  await a.page.locator('.sidebar footer .link', { hasText: 'Settings' }).click()
  await provider.selectOption('anthropic')
  await a.page.locator('dialog.settings .hint', { hasText: 'it ends in WXYZ' }).waitFor()
  await a.page.locator('dialog.settings').getByRole('button', { name: 'Close' }).click()

  // Which models there are is asked of the providers, each with its own key
  // and nothing else. A new one shows while the settings are open.
  {
    const claudeHost = 'api.anthropic.com'
    const gptHost = 'api.openai.com'
    const settings = a.page.locator('dialog.settings')
    const options = () => a.page.getByLabel('Model').locator('option').allInnerTexts()
    const opened = async () => {
      listed.length = 0
      await a.page.locator('.sidebar footer .link', { hasText: 'Settings' }).click()
      await eventually(() => assert.deepEqual(listed.map(({ url }) => new URL(url).hostname).sort(), [claudeHost, gptHost]), 'both are asked')
    }
    const closed = () => settings.getByRole('button', { name: 'Close' }).click()
    const opus = claude('claude-opus-5-5', 'Claude Opus 5.5')
    const sonnet = claude('claude-sonnet-5-5', 'Claude Sonnet 5.5')
    lists[claudeHost] = [claude('claude-opus-6', 'Claude Opus 6'), opus, sonnet]
    lists[gptHost] = [{ id: 'gpt-6.2-sol' }, { id: 'gpt-image-2' }, { id: 'gpt-5.4-mini' }]
    await opened()
    await eventually(async () => assert.deepEqual(await options(), ['Claude Opus 6', 'Claude Opus 5.5', 'Claude Sonnet 5.5']), 'the new model is offered')
    assert.equal(await a.page.getByLabel('Model').inputValue(), 'claude-opus-5-5')
    for (const { url, headers } of listed) {
      const [mine, other] = url.includes(claudeHost) ? [KEY, openaiKey] : [openaiKey, KEY]
      assert.ok(JSON.stringify(headers).includes(mine) && !JSON.stringify(headers).includes(other))
      for (const header of ['cookie', 'referer']) assert.equal(headers[header], undefined, header)
    }
    await provider.selectOption('openai')
    await eventually(async () => assert.deepEqual(await options(), ['GPT-6.2 Sol', 'GPT-5.4 mini']), 'and that of the other provider')
    assert.equal(await a.page.getByLabel('Model').inputValue(), 'gpt-5.4-mini')
    await provider.selectOption('anthropic')
    await a.page.getByLabel('Model').selectOption('claude-opus-6')
    await closed()

    // It is retired: it stays the chosen one, shown as gone, and nothing is read until another is chosen.
    lists[claudeHost] = [opus, sonnet]
    await opened()
    await settings.locator('.message', { hasText: 'Claude Opus 6 is no longer available. Choose another model' }).waitFor()
    assert.deepEqual(await options(), ['Claude Opus 6 (no longer available)', 'Claude Opus 5.5', 'Claude Sonnet 5.5'])
    assert.equal(await a.page.getByLabel('Model').inputValue(), 'claude-opus-6')
    await shot(a.page, 'model-gone')
    await closed()
    await saved(a.page)

    // The provider fails from here on, and the page is opened again: the last list holds.
    delete lists[claudeHost]
    delete lists[gptHost]
    await a.page.reload()
    await a.page.locator('.sidebar').waitFor()
    const before = asked.length
    await a.page.getByRole('button', { name: 'Add a recipe' }).click()
    await a.page.locator('dialog.scan .nokey', { hasText: 'Claude Opus 6 is no longer available.' }).waitFor()
    await kind(a.page, 'Text')
    await a.page.locator('dialog.scan [name=text]').fill('Lentil soup.')
    await read(a.page)
    await a.page.locator('dialog.scan .message', { hasText: 'Choose another model' }).waitFor()
    assert.equal(asked.length, before)
    await a.page.locator('dialog.scan .nokey button').click()
    assert.deepEqual(await options(), ['Claude Opus 6 (no longer available)', 'Claude Opus 5.5', 'Claude Sonnet 5.5'])
    await a.page.getByLabel('Model').selectOption('claude-opus-5-5')
    await eventually(async () => assert.deepEqual(await options(), ['Claude Opus 5.5', 'Claude Sonnet 5.5']), 'the one that is gone is not offered')
    assert.equal(await settings.locator('.message', { hasText: 'no longer available' }).count(), 0)
    await closed()

    // Asked twice, the first answer comes last: it takes back nothing of the second.
    const held = []
    lists[claudeHost] = () => new Promise((resolve) => held.push(resolve))
    await opened()
    await closed()
    await opened()
    await eventually(() => assert.equal(held.length, 2), 'both questions wait')
    held[1]([claude('claude-opus-7', 'Claude Opus 7'), opus, sonnet])
    await eventually(async () => assert.deepEqual(await options(), ['Claude Opus 7', 'Claude Opus 5.5', 'Claude Sonnet 5.5']), 'the later answer is taken')
    await a.page.getByLabel('Model').selectOption('claude-opus-7')
    const late = a.page.waitForEvent('requestfinished', (request) => request.method() === 'GET' && request.url().includes(claudeHost))
    held[0]([opus, sonnet])
    await late
    await a.page.waitForTimeout(300)
    assert.deepEqual(await options(), ['Claude Opus 7', 'Claude Opus 5.5', 'Claude Sonnet 5.5'])
    assert.deepEqual([(await model(a.page, 'settings')).model, (await model(a.page, 'settings')).modelAvailable], ['claude-opus-7', true])
    await a.page.getByLabel('Model').selectOption('claude-opus-5-5')
    await closed()

    // The last model of a provider goes: nothing is offered, and its key can still be reached, also from the other provider.
    lists[claudeHost] = [{ ...opus, lifecycle: 'retired' }]
    await opened()
    await settings.locator('.message', { hasText: 'This key has no model that can read recipes.' }).waitFor()
    assert.deepEqual(await options(), ['Claude Opus 5.5 (no longer available)'])
    await provider.selectOption('openai')
    await eventually(async () => assert.equal((await model(a.page, 'settings')).model, 'gpt-5.4-mini'), 'the other provider')
    await provider.selectOption('anthropic')
    await settings.locator('.hint', { hasText: 'it ends in WXYZ' }).waitFor()
    assert.equal((await model(a.page, 'settings')).modelAvailable, false)
    assert.ok(await a.page.getByRole('button', { name: 'Keep this key' }).isVisible())
    await shot(a.page, 'no-model')
    await closed()
    lists[claudeHost] = [opus, sonnet]
    await opened()
    await eventually(async () => assert.deepEqual(await options(), ['Claude Opus 5.5', 'Claude Sonnet 5.5']), 'they are back')
    await closed()
    delete lists[claudeHost]

    // A failed refresh leaves a choice that was good alone.
    await opened()
    await a.page.waitForTimeout(300)
    assert.deepEqual(await options(), ['Claude Opus 5.5', 'Claude Sonnet 5.5'])
    assert.equal((await model(a.page, 'settings')).modelAvailable, true)
    await closed()
  }

  // A recipe is read from text. Claude hears the text and the key, and
  // nothing of the account: no session, no cookie, not where it came from.
  await a.page.getByRole('button', { name: 'Add a recipe' }).click()
  assert.equal(await a.page.locator('dialog.scan .nokey').isVisible(), false)
  await kind(a.page, 'Text')
  await a.page.locator('dialog.scan [name=text]').fill('Lentil soup. 250 g red lentils, an onion. Boil for 25 minutes.')
  answers.push(() => says(written(' Linsensuppe ', { source: 'Tante Erna', unclear: ['Menge der Linsen'] })))
  await shot(a.page, 'add')
  await read(a.page)
  await a.page.locator('dialog.recipeform').waitFor()
  {
    const { url, method, headers, body } = asked.at(-1)
    assert.equal(`${method} ${url}`, 'POST https://api.anthropic.com/v1/messages')
    assert.equal(headers['x-api-key'], KEY)
    assert.equal(headers['anthropic-version'], '2026-10-21')
    assert.equal(headers['anthropic-dangerous-direct-browser-access'], 'true')
    assert.equal(headers['content-type'], 'application/json')
    for (const header of ['authorization', 'cookie', 'referer']) assert.equal(headers[header], undefined, header)
    assert.equal(body.model, 'claude-opus-5-5')
    assert.match(body.system, /in Deutsch/)
    assert.equal(body.output_config.format.type, 'json_schema')
    assert.equal(body.tools, undefined)
    assert.match(body.messages[0].content[0].text, /250 g red lentils/)
    // Nothing of the account is in it: not the user, not the server, not the note.
    assert.ok(!/davide|127\.0\.0\.1|a note, not a recipe/.test(JSON.stringify(body)))
    assert.ok(!JSON.stringify(body).includes(KEY))
  }
  // What was read fills the form, to be checked: with what was not certain on top.
  assert.match(await a.page.locator('dialog.recipeform .read').innerText(), /Claude Opus 5\.5 read this\. Check it against the original/)
  assert.deepEqual(await a.page.locator('dialog.recipeform .unclear li').allInnerTexts(), ['Menge der Linsen'])
  assert.equal(await field(a.page, 'title').inputValue(), 'Linsensuppe')
  assert.equal(await field(a.page, 'source').inputValue(), 'Tante Erna')
  assert.deepEqual([await field(a.page, 'servings').inputValue(), await field(a.page, 'prep').inputValue(), await field(a.page, 'cook').inputValue()], ['4', '10', '25'])
  assert.deepEqual(await lines(a.page), ['250|g|rote Linsen|', '1||Zwiebel|gewürfelt', 'Zum Servieren', '1/2||Zitrone|'])
  assert.equal(await field(a.page, 'steps').inputValue(), 'Linsen waschen.\n\nAlles 25 Minuten kochen.')
  assert.equal(await field(a.page, 'tags').inputValue(), 'suppe vegan')
  assert.deepEqual([await field(a.page, 'kcal').inputValue(), await field(a.page, 'protein').inputValue(), await field(a.page, 'carbs').inputValue(), await field(a.page, 'fat').inputValue()], ['310', '18', '42', '6'])
  await shot(a.page, 'check')
  // It is corrected before it is saved: the amount that was not certain.
  await a.page.getByLabel('Amount, line 1').fill('300')
  await a.page.getByRole('button', { name: 'Add the recipe' }).click()
  await a.page.locator('.recipe .title', { hasText: 'Linsensuppe' }).waitFor()
  const soup = (await model(a.page, 'list', {}))[0]
  assert.equal(soup.origin, 'text')
  assert.equal(soup.totalMinutes, 35)
  assert.deepEqual(soup.nutrition, { kcal: 310, protein: 18, carbs: 42, fat: 6, estimated: true })
  assert.match(await a.page.locator('.recipe .origin').innerText(), /Read from text/)
  assert.equal(await a.page.locator('.recipe .facts').innerText(), 'Prepare 10 min · Cook 25 min · 35 min in all')
  assert.deepEqual(await a.page.locator('.recipe .ingredients li').allInnerTexts(), ['300 g\nrote Linsen', '1\nZwiebel, gewürfelt', 'Zum Servieren', '1/2\nZitrone'])
  assert.deepEqual(await a.page.locator('.recipe .steps li').allInnerTexts(), ['Linsen waschen.', 'Alles 25 Minuten kochen.'])
  assert.match(await a.page.locator('.recipe .nutrition').innerText(), /^310 kcal · 18 g protein · 42 g carbohydrates · 6 g fat — an estimate/)

  // The ingredients are worked out for as many as are at the table.
  assert.equal(await a.page.locator('.scale output').innerText(), '4 servings')
  for (let i = 0; i < 4; i++) await a.page.getByRole('button', { name: 'More', exact: true }).click()
  assert.equal(await a.page.locator('.scale output').innerText(), '8 servings')
  assert.deepEqual(await a.page.locator('.recipe .ingredients .amount').allInnerTexts(), ['600 g', '2', '1'])
  await a.page.getByRole('button', { name: 'Fewer', exact: true }).click()
  await a.page.getByRole('button', { name: 'As written (4)' }).click()
  assert.deepEqual(await a.page.locator('.recipe .ingredients .amount').allInnerTexts(), ['300 g', '1', '1/2'])
  await shot(a.page, 'recipe')

  // A recipe on paper: its pages are photographed, read in their order,
  // and kept with the recipe as they were taken.
  await a.page.locator('.pane .up').click()
  await a.page.getByRole('button', { name: 'Add a recipe' }).click()
  await a.page.locator('dialog.scan [name=pictures]').setInputFiles([
    { name: 'page-1.png', mimeType: 'image/png', buffer: page1 },
    { name: 'page-2.png', mimeType: 'image/png', buffer: page2 },
  ])
  await eventually(async () => assert.equal(await a.page.locator('dialog.scan .chosen li').count(), 2), 'two pages are chosen')
  await a.page.locator('dialog.scan [name=hint]').fill('my aunt’s handwriting')
  answers.push(() => says(written('Apfelkuchen', { tags: ['Kuchen'], nutrition: { kcal: 0, protein_g: 0, carbs_g: 0, fat_g: 0 }, cook_minutes: 50 })))
  await read(a.page)
  await a.page.locator('dialog.recipeform').waitFor()
  {
    const { body } = asked.at(-1)
    const content = body.messages[0].content
    assert.deepEqual(content.map((block) => block.type), ['image', 'image', 'text'])
    // The pictures go as the model reads them: JPEGs, no larger than it takes.
    for (const block of content.slice(0, 2)) {
      assert.equal(block.source.media_type, 'image/jpeg')
      assert.ok(Buffer.from(block.source.data, 'base64').subarray(0, 3).equals(Buffer.from([0xff, 0xd8, 0xff])))
    }
    assert.match(content[2].text, /recipe on paper.*my aunt’s handwriting$/s)
  }
  assert.match(await a.page.locator('dialog.recipeform .option').innerText(), /Keep the 2 photos with the recipe/)
  await a.page.getByRole('button', { name: 'Add the recipe' }).click()
  await a.page.locator('.recipe .title', { hasText: 'Apfelkuchen' }).waitFor()
  await eventually(async () => assert.equal(await a.page.locator('.recipe .photos .thumb').count(), 2), 'the pages are kept')
  await eventually(async () => assert.equal(await a.page.locator('.photobar .message').innerText(), ''), 'the photos are sent')
  await saved(a.page)
  const cake = (await model(a.page, 'list', { text: 'apfel' }))[0]
  const pages = await model(a.page, 'photosOf', cake.id)
  assert.deepEqual(pages.map(({ role, mime, size }) => [role, mime, size]), [['page', 'image/png', page1.length], ['page', 'image/png', page2.length]])
  assert.equal(cake.origin, 'paper')
  assert.equal(cake.nutrition, null)
  // The first of them is shown for the recipe, until another is chosen.
  assert.equal(cake.picture, pages[0].id)
  assert.equal(await a.page.locator('.recipe .photos .role').count(), 2)
  assert.ok(chunks().length >= 2)
  // The photo itself opens as it was sent.
  await a.page.locator('.recipe .photos .thumb').nth(1).click()
  await a.page.locator('dialog.photo img:not(.small)').waitFor()
  assert.match(await a.page.locator('dialog.photo strong').innerText(), /Photo 2 of 2 · the recipe was read from this/)
  assert.deepEqual(await a.page.evaluate(async (id) => [...new Uint8Array(await (await window.myrecipes.recipes.photo(id)).picture.arrayBuffer())].length, pages[1].id), page2.length)
  await a.page.getByRole('button', { name: 'Show for the recipe' }).click()
  await eventually(async () => assert.equal((await model(a.page, 'recipe', cake.id)).picture, pages[1].id), 'the other photo is shown for it')
  await shot(a.page, 'photo')
  await a.page.locator('dialog.photo').getByRole('button', { name: 'Close' }).click()

  // A finished dish: what is suggested says that it is a guess.
  await a.page.locator('.pane .up').click()
  await a.page.getByRole('button', { name: 'Add a recipe' }).click()
  await kind(a.page, 'A finished dish')
  await a.page.locator('dialog.scan [name=pictures]').setInputFiles([{ name: 'dish.png', mimeType: 'image/png', buffer: page1 }])
  answers.push(() => says(written('Grünes Curry', { tags: ['thai'], cook_minutes: 0, prep_minutes: 20 })))
  await read(a.page)
  await a.page.locator('dialog.recipeform').waitFor()
  assert.match(asked.at(-1).body.messages[0].content.at(-1).text, /finished dish/)
  assert.match(await a.page.locator('dialog.recipeform .read').innerText(), /suggests this from the photo: a guess/)
  await a.page.getByRole('button', { name: 'Add the recipe' }).click()
  await a.page.locator('.recipe .origin', { hasText: 'Suggested from a photo of the dish: a guess' }).waitFor()
  await eventually(async () => assert.equal(await a.page.locator('.recipe .photos .thumb').count(), 1), 'the dish is kept')
  await eventually(async () => assert.equal(await a.page.locator('.photobar .message').innerText(), ''), 'the photo is sent')
  assert.equal(await a.page.locator('.recipe .photos .role').count(), 0)
  await a.page.locator('.pane .up').click()
  assert.equal(await a.page.locator('.recipes li', { hasText: 'Grünes Curry' }).locator('.badge').innerText(), 'Suggested')

  // A link: Claude fetches the page itself, and may take more than one
  // answer for it. The page is where the recipe is from.
  await a.page.getByRole('button', { name: 'Add a recipe' }).click()
  await kind(a.page, 'A link')
  await a.page.locator('dialog.scan [name=link]').fill('example.org/pasta')
  await read(a.page)
  await a.page.locator('dialog.scan .message', { hasText: /begins with https:\/\// }).waitFor()
  await a.page.locator('dialog.scan [name=link]').fill('https://example.org/pasta')
  const fetching = [{ type: 'server_tool_use', id: 'srvtoolu_1', name: 'web_fetch', input: { url: 'https://example.org/pasta' } }]
  answers.push(() => ({ status: 200, body: { model: 'claude-opus-5-5', stop_reason: 'pause_turn', content: fetching } }))
  answers.push(() => says(written('Pasta al limone', { tags: [], servings: 0, nutrition: { kcal: 0, protein_g: 0, carbs_g: 0, fat_g: 0 } })))
  const before = asked.length
  await read(a.page)
  await a.page.locator('dialog.recipeform').waitFor()
  assert.equal(asked.length, before + 2)
  assert.equal(asked.at(-2).body.tools[0].name, 'web_fetch')
  assert.match(asked.at(-2).body.messages[0].content[0].text, /https:\/\/example\.org\/pasta/)
  // What it had done so far goes back as it came, to be taken up.
  assert.deepEqual(asked.at(-1).body.messages.map(({ role }) => role), ['user', 'assistant'])
  assert.deepEqual(asked.at(-1).body.messages[1].content, fetching)
  assert.equal(await field(a.page, 'source').inputValue(), 'https://example.org/pasta')
  await a.page.getByRole('button', { name: 'Add the recipe' }).click()
  await a.page.locator('.recipe .title', { hasText: 'Pasta al limone' }).waitFor()
  const from = a.page.locator('.recipe .source a')
  assert.deepEqual([await from.innerText(), await from.getAttribute('href'), await from.getAttribute('rel')], ['example.org', 'https://example.org/pasta', 'noopener noreferrer'])
  // A source that only looks like an address is shown as the words it is.
  const pasta = (await model(a.page, 'list', {})).find(({ title }) => title === 'Pasta al limone')
  const others = ['title', 'servings', 'prepMinutes', 'cookMinutes', 'ingredients', 'steps', 'notes', 'tags', 'nutrition']
  for (const odd of ['https://example.com:abc', 'http://', 'https://[half']) {
    await model(a.page, 'saveRecipe', pasta.id, { source: odd, untouched: others })
    await eventually(async () => assert.equal(await a.page.locator('.recipe .source').innerText(), `From ${odd}`), `“${odd}” is shown as it is written`)
    assert.equal(await a.page.locator('.recipe .source a').count(), 0)
    assert.equal(await a.page.locator('.recipe .title').innerText(), 'Pasta al limone')
  }
  await model(a.page, 'saveRecipe', pasta.id, { source: 'https://example.org/pasta', untouched: others })
  await eventually(async () => assert.equal(await a.page.locator('.recipe .source a').innerText(), 'example.org'), 'the address is a link again')
  // Without servings the amounts are multiplied.
  assert.equal(await a.page.locator('.scale output').innerText(), '× 1')
  await a.page.getByRole('button', { name: 'More', exact: true }).click()
  assert.deepEqual(await a.page.locator('.recipe .ingredients .amount').allInnerTexts(), ['500 g', '2', '1'])
  await a.page.locator('.pane .up').click()

  // What goes wrong is said in words, and the form stays as it was.
  await a.page.getByRole('button', { name: 'Add a recipe' }).click()
  await kind(a.page, 'Text')
  await a.page.locator('dialog.scan [name=text]').fill('Not a recipe at all.')
  const wrong = async (answer, said) => {
    answers.push(answer)
    await read(a.page)
    await a.page.locator('dialog.scan .message', { hasText: said }).waitFor()
    assert.equal(await a.page.locator('dialog.scan [name=text]').inputValue(), 'Not a recipe at all.')
  }
  await wrong(() => ({ status: 401, body: { type: 'error', error: { type: 'authentication_error', message: 'invalid x-api-key' } } }), 'The API key was not accepted. Check it in the settings.')
  await wrong(() => ({ status: 400, body: { type: 'error', error: { type: 'invalid_request_error', message: 'Your credit balance is too low to access the Anthropic API.' } } }), 'no credit left')
  await wrong(() => ({ status: 529, body: { type: 'error', error: { type: 'overloaded_error', message: 'Overloaded' } } }), 'Claude is busy or has a problem right now')
  await wrong(() => ({ status: 200, body: { model: 'claude-opus-5-5', stop_reason: 'refusal', content: [] } }), 'Claude declined to read this.')
  await wrong(() => says({ ...written(''), found: false, problem: 'Das ist kein Rezept.' }), 'Das ist kein Rezept.')
  // Sent on to somewhere else, the question does not follow: the key and
  // what is to be read go to the address they were written for and to no
  // other. No answer comes of it, and nothing reaches the other server.
  await wrong(() => ({ status: 307, headers: { location: `${elsewhere}/v1/messages` }, body: {} }), 'Claude cannot be reached.')
  for (const status of [307, 308, 302, 301, 303]) {
    const answer = await a.page.evaluate(([url, key]) => window.myrecipes.recipes.ask({
      url, body: '{"messages":"what is to be read"}',
      headers: [{ name: 'content-type', value: 'application/json' }, { name: 'x-api-key', value: key }, { name: 'anthropic-version', value: '2026-10-21' }],
    }), [`${forwarder}/v1/messages?status=${status}`, KEY])
    assert.deepEqual(answer, { status: 0, body: '' }, `a ${status} is no answer`)
  }
  assert.deepEqual(strayed, [])
  // Reading can be given up: the answer that comes after is not waited for.
  let late
  answers.push(() => new Promise((resolve) => { late = () => resolve(says(written('Too late'))) }))
  await read(a.page)
  await a.page.locator('dialog.scan .message', { hasText: 'Claude Opus 5.5 is reading' }).waitFor()
  assert.equal(await a.page.evaluate(() => window.myrecipes.recipes.hasDraft()), true)
  await a.page.getByRole('button', { name: 'Stop' }).click()
  await a.page.getByRole('button', { name: 'Read it' }).waitFor()
  late()
  assert.equal(await a.page.evaluate(() => window.myrecipes.recipes.hasDraft()), false)
  // Typed in instead: a recipe needs no reading.
  await a.page.getByRole('button', { name: 'Type it in instead' }).click()
  await field(a.page, 'title').fill('Tomato salad')
  await a.page.getByRole('button', { name: 'Add an ingredient' }).click()
  await a.page.getByLabel('Amount, line 1').fill('4')
  await a.page.getByLabel('Ingredient, line 1').fill('tomatoes')
  await a.page.getByRole('button', { name: 'Add a heading' }).click()
  await a.page.getByLabel('Heading, line 2').fill('Dressing')
  await a.page.getByRole('button', { name: 'Add an ingredient' }).click()
  await a.page.getByLabel('Amount, line 3').fill('2')
  await a.page.getByLabel('Unit, line 3').fill('tbsp')
  await a.page.getByLabel('Ingredient, line 3').fill('olive oil')
  // A line is moved, and one is taken out again.
  await a.page.getByRole('button', { name: 'Add an ingredient' }).click()
  await a.page.getByLabel('Ingredient, line 4').fill('salt')
  await a.page.getByRole('button', { name: 'Move line 4 up' }).click()
  assert.deepEqual(await lines(a.page), ['4||tomatoes|', 'Dressing', '||salt|', '2|tbsp|olive oil|'])
  await a.page.getByRole('button', { name: 'Remove line 3' }).click()
  await field(a.page, 'steps').fill('Slice the tomatoes.\nDress them.')
  await field(a.page, 'tags').fill('salad vegan')
  await field(a.page, 'prep').fill('5')
  await a.page.getByRole('button', { name: 'Add the recipe' }).click()
  await a.page.locator('.recipe .title', { hasText: 'Tomato salad' }).waitFor()
  assert.equal(await a.page.locator('.recipe .origin').count(), 1)
  await saved(a.page)
  assert.equal(await a.page.locator('.recipe .origin').count(), 0)
  await a.page.locator('.pane .up').click()
  assert.deepEqual(await titles(a.page), ['Apfelkuchen', 'Grünes Curry', 'Linsensuppe', 'Pasta al limone', 'Tomato salad'])
  assert.deepEqual(await counts(a.page), { 'All recipes': '5', Photos: '3', Search: '', '#kuchen': '1', '#salad': '1', '#suppe': '1', '#thai': '1', '#vegan': '2' })
  await shot(a.page, 'list')

  // Lists: by tag, by words, in another order.
  await view(a.page, '#vegan')
  assert.deepEqual(await titles(a.page), ['Linsensuppe', 'Tomato salad'])
  await view(a.page, 'All recipes')
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('zitrone')
  assert.deepEqual(await titles(a.page), ['Apfelkuchen', 'Grünes Curry', 'Linsensuppe', 'Pasta al limone'])
  await a.page.getByRole('searchbox', { name: 'Search' }).fill('')
  await a.page.getByLabel('Order').selectOption('time')
  assert.deepEqual(await titles(a.page), ['Tomato salad', 'Grünes Curry', 'Linsensuppe', 'Pasta al limone', 'Apfelkuchen'])
  await a.page.getByLabel('Order').selectOption('title')

  // A search is put together and saved as a view.
  await view(a.page, 'Search')
  await a.page.locator('.searchbox').getByLabel('Where to look').selectOption('time')
  await a.page.locator('.searchbox .q-cmp').selectOption('lt')
  await a.page.locator('.searchbox .q-value').first().fill('30')
  await eventually(async () => assert.deepEqual(await titles(a.page), ['Grünes Curry', 'Tomato salad']), 'the quick ones are found')
  assert.equal(await a.page.locator('.searchbox .words').innerText(), 'minutes < 30')
  await a.page.getByLabel('Name of the view').fill('Quick')
  await a.page.getByRole('button', { name: 'Save as view' }).click()
  assert.equal((await counts(a.page)).Quick, '2')
  await shot(a.page, 'view')
  await saved(a.page)

  // The other device has it all with the sync: the recipes, the small
  // pictures, the settings, and the key, so that it reads as well.
  const b = await device('b', recipesOrigin)
  await signIn(b.page)
  await eventually(async () => assert.deepEqual(await titles(b.page), ['Apfelkuchen', 'Grünes Curry', 'Linsensuppe', 'Pasta al limone', 'Tomato salad']), 'the other device has the recipes')
  assert.deepEqual(await model(b.page, 'settings'), await model(a.page, 'settings'))
  assert.equal((await model(b.page, 'settings')).language, 'Deutsch')
  assert.ok((await b.page.locator('.recipes li', { hasText: 'Apfelkuchen' }).locator('img.picture').getAttribute('src')).startsWith('data:image/jpeg;base64,'))
  await b.page.getByRole('button', { name: 'Add a recipe' }).click()
  await kind(b.page, 'Text')
  await b.page.locator('dialog.scan [name=text]').fill('Bread: flour, water, salt, yeast.')
  answers.push(() => says(written('Brot', { tags: [] }), { model: 'claude-sonnet-5-5' }))
  await b.page.evaluate(() => window.myrecipes.recipes.setModel('claude-haiku-5-5'))
  await read(b.page)
  await b.page.locator('dialog.recipeform').waitFor()
  assert.equal(asked.at(-1).device, 'b')
  assert.equal(asked.at(-1).headers['x-api-key'], KEY)
  assert.equal(asked.at(-1).body.model, 'claude-haiku-5-5')
  // The smallest model has no other to stand in for it.
  assert.equal(asked.at(-1).body.fallbacks, undefined)
  assert.equal(asked.at(-2).body.fallbacks, 'default')
  // The model that read it is named: the one that answered.
  assert.match(await b.page.locator('dialog.recipeform .read').innerText(), /^Claude Sonnet 5\.5 read this/)
  // What was read is a recipe once it is checked and added, and not
  // before: the page left with the form open, there is none.
  assert.equal(await b.page.evaluate(() => window.myrecipes.recipes.hasDraft()), true)
  await field(b.page, 'notes').fill('Not looked at yet.')
  await b.page.reload()
  await b.page.locator('.sidebar').waitFor()
  await eventually(async () => assert.deepEqual(await titles(b.page), ['Apfelkuchen', 'Grünes Curry', 'Linsensuppe', 'Pasta al limone', 'Tomato salad']), 'the recipes are shown again')
  assert.equal(await b.page.locator('dialog.recipeform').count(), 0)
  assert.equal((await model(b.page, 'list', {})).some(({ title }) => title === 'Brot'), false)
  // What is typed in is kept when the page goes: that is the cook's own.
  await b.page.getByRole('button', { name: 'Add a recipe' }).click()
  await b.page.getByRole('button', { name: 'Type it in instead' }).click()
  await field(b.page, 'title').fill('Typed and left')
  await b.page.reload()
  await b.page.locator('.sidebar').waitFor()
  await eventually(async () => assert.equal((await model(b.page, 'list', {})).some(({ title }) => title === 'Typed and left'), true), 'what was typed is kept')
  await model(b.page, 'trashRecipe', (await model(b.page, 'list', {})).find(({ title }) => title === 'Typed and left').id)
  assert.equal(await model(b.page, 'emptyBin'), 1)
  await saved(b.page)

  // Two devices change one recipe at once: what each changed holds.
  await sync(a.page)
  await eventually(async () => assert.equal((await model(a.page, 'settings')).model, 'claude-haiku-5-5'), 'the model is the account’s')
  await view(a.page, 'All recipes')
  await a.page.locator('.recipes .what', { hasText: 'Linsensuppe' }).click()
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await field(a.page, 'title').fill('Rote Linsensuppe')
  await model(b.page, 'saveRecipe', soup.id, { notes: 'Mit Zitrone servieren.', untouched: ['title', 'source', 'servings', 'prepMinutes', 'cookMinutes', 'ingredients', 'steps', 'tags', 'nutrition'] })
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => assert.equal((await model(a.page, 'recipe', soup.id)).notes, 'Mit Zitrone servieren.'), 'the notes came')
  await a.page.locator('dialog.recipeform').getByRole('button', { name: 'Save' }).click()
  await a.page.locator('.recipe .title', { hasText: 'Rote Linsensuppe' }).waitFor()
  assert.equal((await model(a.page, 'recipe', soup.id)).notes, 'Mit Zitrone servieren.')
  // The numbers that were worked out are no longer an estimate once they are corrected.
  await a.page.getByRole('button', { name: 'Edit', exact: true }).click()
  await field(a.page, 'kcal').fill('330')
  await a.page.locator('dialog.recipeform').getByRole('button', { name: 'Save' }).click()
  await eventually(async () => assert.deepEqual((await model(a.page, 'recipe', soup.id)).nutrition, { kcal: 330, protein: 18, carbs: 42, fat: 6, estimated: false }), 'the correction is kept')
  assert.equal(await a.page.locator('.recipe .nutrition').innerText(), '330 kcal · 18 g protein · 42 g carbohydrates · 6 g fat')
  await saved(a.page)

  // A recipe goes to the bin with its photos, and comes back; emptied, the server lets go of them.
  const kept = chunks().length
  await a.page.locator('.pane .up').click()
  await a.page.locator('.recipes .what', { hasText: 'Apfelkuchen' }).click()
  await a.page.getByRole('button', { name: 'Delete', exact: true }).click()
  await a.page.locator('.toast', { hasText: '“Apfelkuchen” is in the bin.' }).waitFor()
  assert.deepEqual((await counts(a.page)).Photos, '1')
  await a.page.locator('.toast button', { hasText: 'Undo' }).click()
  assert.deepEqual((await counts(a.page)).Photos, '3')
  await a.page.locator('.recipes .what', { hasText: 'Apfelkuchen' }).click()
  await a.page.getByRole('button', { name: 'Delete', exact: true }).click()
  await view(a.page, 'Bin')
  assert.match(await a.page.locator('.recipes .binned .meta').innerText(), /with 2 photos$/)
  await a.page.getByRole('button', { name: 'Empty bin' }).click()
  await a.page.locator('.toast', { hasText: '1 recipe deleted for good.' }).waitFor()
  await saved(a.page)
  await eventually(async () => assert.ok(chunks().length < kept, `${chunks().length} of ${kept} chunks are left`), 'the server lets go of the photos')
  await sync(b.page)
  await eventually(async () => assert.deepEqual(await titles(b.page), ['Grünes Curry', 'Pasta al limone', 'Rote Linsensuppe', 'Tomato salad']), 'the other device follows')

  // The export has every recipe, and not the key.
  const exported = await model(a.page, 'exportJson')
  assert.deepEqual(JSON.parse(exported).recipes.map(({ title }) => title).sort(), ['Grünes Curry', 'Pasta al limone', 'Rote Linsensuppe', 'Tomato salad'])
  assert.ok(!exported.includes(KEY) && !exported.includes('WXYZ'))
  // The key is nowhere a page can read it in the clear: not in what the browser keeps.
  assert.equal(await a.page.evaluate((key) => JSON.stringify({ ...localStorage }).includes(key) || JSON.stringify({ ...sessionStorage }).includes(key), KEY), false)

  // The key is forgotten on every device at once.
  await a.page.locator('.sidebar footer .link', { hasText: 'Settings' }).click()
  await a.page.getByRole('button', { name: 'Forget the key' }).click()
  await a.page.locator('dialog.settings .hint', { hasText: 'No key yet.' }).waitFor()
  await a.page.locator('dialog.settings').getByRole('button', { name: 'Close' }).click()
  await saved(a.page)
  await sync(b.page)
  await eventually(async () => assert.equal((await model(b.page, 'settings')).hasKey, false), 'the other device has no key either')

  // Forgetting Claude left the OpenAI key available on the other device.
  await b.page.locator('.sidebar footer .link', { hasText: 'Settings' }).click()
  await b.page.getByLabel('Provider').selectOption('openai')
  await b.page.locator('dialog.settings .hint', { hasText: 'it ends in 5678' }).waitFor()
  await b.page.getByRole('button', { name: 'Forget the key' }).click()
  await b.page.locator('dialog.settings .hint', { hasText: 'No key yet.' }).waitFor()
  await b.page.locator('dialog.settings').getByRole('button', { name: 'Close' }).click()
  await saved(b.page)
  await sync(a.page)
  await eventually(async () => {
    const settings = await model(a.page, 'settings')
    assert.equal(settings.model, 'gpt-5.4-mini')
    assert.equal(settings.hasKey, false)
  }, 'OpenAI key removal and model selection sync independently')

  // Signing out leaves nothing of the account's data in the browser.
  const leaving = await b.context.newPage()
  leaving.on('dialog', (dialog) => dialog.accept())
  await leaving.goto(`${site}/account/`)
  await b.page.getByLabel('Order').selectOption('added')
  assert.notEqual(await b.page.evaluate(() => localStorage.getItem('mysync.recipes.orders')), null)
  const signOut = leaving.getByRole('button', { name: 'Sign out', exact: true })
  await signOut.click()
  await b.page.getByRole('button', { name: 'Sign in' }).waitFor()
  await leaving.close()
  await eventually(async () => assert.deepEqual(await b.page.evaluate(async () => [(await indexedDB.databases()).length, Object.keys(JSON.parse(localStorage.getItem('mysync.session'))).sort(), localStorage.getItem('mysync.recipes.orders')]), [0, ['server', 'username'], null]), 'nothing of the account is left')

  console.log('recipes e2e: all checks passed')
} finally {
  await browser.close()
  server.kill()
  web.close()
  forwarding.close()
  taking.close()
  // Windows may still be releasing the server's SQLite files after kill().
  rmSync(dir, { recursive: true, force: true, maxRetries: 5 })
}
