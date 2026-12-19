// What the notes app, the vault and the tasks do alike around their own screens:
// starting up, opening what is stored, the sync's status line, and leaving
// when another tab or the server takes the account away.

import init from './core/mysync_core.js'
import { signedOutByServer } from './account.js'
import { h } from './dom.js'
import { loadSession, openRecords, watchSession } from './storage.js'
import { rememberTheme } from './theme.js'

const root = document.getElementById('app')

export const show = (...content) => root.replaceChildren(...content)

// What to say on the screen that follows a reload.
const noticeKey = (app) => `${app}.notice`
// The name the user reads. The notes app is "mynotes"; what it stores in the
// browser keeps the name it has always had, "mysync", so nothing is orphaned.
const shown = (app) => (app === 'mysync' ? 'mynotes' : app)

function takeNotice(app) {
  const notice = sessionStorage.getItem(noticeKey(app)) || ''
  sessionStorage.removeItem(noticeKey(app))
  return notice
}

/**
 * Starts the app called `app` ("mysync", "myvault", "mytasks", "mycontacts", "mybooks", "myrecipes", "myrepos"): `open(session)` when
 * the site is signed in, `signIn(last, notice)` when it is not. `before`
 * runs once the core is loaded.
 */
export function startApp({ app, open, signIn, before = () => {} }) {
  const start = async () => {
    // Keeps a copy of the app in the browser, so it opens with no connection (sw.js).
    if ('serviceWorker' in navigator) navigator.serviceWorker.register('sw.js').catch(() => {})
    await init({ module_or_path: WASM_FILE })
    before()
    // Signed in or out on another page of the site: this one follows. What
    // is being written is stored as the page goes.
    watchSession(() => location.reload())
    const session = loadSession()
    if (session?.token) await open(session)
    else await signIn(session, takeNotice(app))
  }
  start().catch((error) => {
    show(h('div.signin', {}, h('h1', {}, shown(app)), h('p.message', {}, `The app could not start: ${error?.message || error}`)))
  })
}

/**
 * Opens what the app keeps in this browser for the account: `{ records, model }`,
 * the model a `Model` (see sync.js). `what` names it in the message when it
 * cannot be opened ("notes", "logins").
 */
export async function openStored(Model, session, app, what) {
  // Asks the browser not to clear what is kept here when it runs short of space.
  navigator.storage?.persist?.().catch(() => {})
  let records
  try {
    records = await openRecords(session, app)
    const model = new Model({ session, records, stored: await records.all(), app })
    rememberTheme(session, model.replica)
    model.addEventListener('synced', () => rememberTheme(session, model.replica))
    return { records, model }
  } catch (error) {
    // The sign-in is the whole site's and stays: the other pages have
    // nothing to do with what went wrong here.
    records?.close()
    throw new Error(`The ${what} stored in this browser could not be opened (${error?.message || error}).`)
  }
}

/** The sync's status line, which is also the button that syncs now. It keeps itself up to date. */
export function statusButton(model) {
  const button = h('button.status', { type: 'button', title: 'Sync now', onclick: () => model.syncNow() })
  const render = () => {
    const { text, kind } = model.status
    button.textContent = text
    button.dataset.kind = kind
  }
  model.addEventListener('change', render)
  model.addEventListener('status', render)
  render()
  return button
}

/** Another tab took the account over: this one stops and says so. */
export function showTakenOver(app) {
  show(h('div.signin', {}, h('h1', {}, shown(app)), h('p', {}, `${shown(app)} was opened in another tab, which has taken over.`), h('button.primary', { type: 'button', onclick: () => location.reload() }, 'Use it here')))
}

/**
 * The server ended the session, as it does when the password is changed
 * elsewhere. Everything stays in this browser, unsent changes included, and
 * syncs again after signing in. A fresh page, so that nothing of this one
 * goes on working.
 */
export function leaveSignedOut(app, session) {
  signedOutByServer(session)
  sessionStorage.setItem(noticeKey(app), 'Please sign in again.')
  location.reload()
}
