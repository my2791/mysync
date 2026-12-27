// Accounts: the steps are the core's (client.rs); this carries them out.

import { SignIn, browser_name, check, register_request, registration_open, registration_request } from './core/mysync_core.js'
import { core, send } from './api.js'
import { deleteRecords, forgetBookOrders, forgetRecipeOrders, forgetRepoCache, forgetSynced, loadSession, saveSession, setUnsent, unsentIn } from './storage.js'

// Stretching the password takes a second or two and blocks the page while it
// runs; this lets a "working" message appear first.
const nextFrame = () => new Promise((resolve) => setTimeout(resolve, 30))

/** What the account's list of sign-ins calls this browser: "Firefox on macOS". */
const deviceName = () => browser_name(navigator.userAgent)

/**
 * `code` is the one from the authenticator app. Where it is needed and
 * missing, the error has `data.code_required`.
 */
export async function signIn(server, username, password, code = '') {
  const steps = new SignIn(server, username, deviceName())
  try {
    const params = await send(steps.params_request())
    await nextFrame()
    const login = await send(core(() => steps.login_request(password, code, params)))
    return JSON.parse(core(() => steps.session(login)))
  } finally {
    steps.free()
  }
}

export async function createAccount(server, username, password) {
  await nextFrame()
  const answer = await send(core(() => register_request(server, username, password)))
  core(() => check(answer))
  return signIn(server, username, password)
}

export async function registrationOpen(server) {
  if (!server) return false
  return registration_open(await send(registration_request(server)))
}

/** Sets a new password. The notes' key stays; it is wrapped with the new password. */
export async function changePassword(link, currentPassword, newPassword) {
  const params = await send(link.password_params_request())
  await nextFrame()
  const answer = await send(core(() => link.password_request(currentPassword, newPassword, params)))
  core(() => check(answer))
}

/**
 * What the server says of the account: whether two-step sign-in is on, and
 * how many items it holds (undefined from a server too old to say).
 */
export async function accountState(link) {
  const answer = await send(link.account_request())
  return core(() => ({ twoStep: link.two_step_on(answer), items: link.stored_items(answer) }))
}

/** Proves the current password, then starts two-step setup for the authenticator app. */
export async function twoStepSetup(link, currentPassword) {
  const params = await send(link.password_params_request())
  await nextFrame()
  const answer = await send(core(() => link.two_step_setup_request(currentPassword, params)))
  return JSON.parse(core(() => link.two_step_setup(answer)))
}

export async function twoStepEnable(link, code) {
  const answer = await send(core(() => link.two_step_enable_request(code)))
  core(() => check(answer))
}

export async function twoStepDisable(link, code) {
  const answer = await send(core(() => link.two_step_disable_request(code)))
  core(() => check(answer))
}

/**
 * Signs the account out everywhere but here. The devices it signs out keep
 * what they hold and send it after signing in again.
 */
export async function signOutOthers(link) {
  const answer = await send(link.logout_others_request())
  core(() => check(answer))
}

/**
 * The account's sign-ins, this browser's first: `[{ id, name, signedInAt,
 * lastUsedAt, current }]`; null from a server too old to keep the list.
 */
export async function devices(link) {
  const answer = await send(link.devices_request(deviceName()))
  return JSON.parse(core(() => link.devices(answer)))
}

/** Ends one other sign-in from the list. That device keeps what it holds. */
export async function endDevice(link, id) {
  const answer = await send(link.end_device_request(id))
  core(() => check(answer))
}

/** Tells the server the session is over. */
const endSession = (link) => send(link.logout_request())

// Signing out is of the whole site: every app's records go with it.
const APPS = { mysync: 'notes', myvault: 'logins', mytasks: 'tasks', mycontacts: 'contacts', mybooks: 'books', myrecipes: 'recipes', myrepos: 'repository accounts', myfiles: 'files', myfinance: 'finance records' }

/** Asks before signing out when changes would be lost with it; false when the answer is no. */
export function maySignOut() {
  const lost = Object.entries(APPS)
    .map(([app, what]) => [unsentIn(app), what])
    .filter(([count]) => count)
    .map(([count, what]) => `${count} change${count === 1 ? '' : 's'} to your ${what}`)
  return !lost.length || confirm(`Not yet on the server, and lost if you sign out now: ${lost.join(', ')}.\n\nSign out anyway?`)
}

/**
 * Signs out of the site in this browser: only the server's address and the
 * username stay. An app that is open closes its records when it sees the
 * session gone, and they are removed then. Done when they are.
 */
export async function signOut(session, link) {
  endSession(link)
  saveSession({ server: session.server, username: session.username })
  forgetRepoCache()
  forgetBookOrders()
  forgetRecipeOrders()
  // Start every deletion before yielding in case the sign-out tab closes.
  const removals = Object.keys(APPS).map((app) => {
    setUnsent(app, 0)
    forgetSynced(app)
    return deleteRecords(session, app).catch(() => {})
  })
  removals.push(clearOfflineFiles())
  // Removed before anything signs in again and opens them anew. A page that
  // will not let go is not waited for long.
  await Promise.race([Promise.all(removals), new Promise((done) => setTimeout(done, 3000))])
}

async function clearOfflineFiles() {
  if ('caches' in globalThis) await caches.delete('mysync-offline-files').catch(() => {})
}

/**
 * The server ended the session, as it does when the password is changed
 * elsewhere. Everything stays in this browser, unsent changes included, and
 * syncs again after signing in.
 */
export function signedOutByServer(session) {
  if (loadSession()?.token === session.token) saveSession({ server: session.server, username: session.username })
}
