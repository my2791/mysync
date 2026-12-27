// The account page: where an account is made, and where its password and
// its two-step sign-in are changed, for the notes, the vault, the tasks and the contacts alike. Its
// sign-in is the site's: signed in here is signed in to the apps.

import init, { Replica, Session } from '../core/mysync_core.js'
import { core, send } from '../api.js'
import { applyTheme, rememberTheme } from '../theme.js'
import { accountState, createAccount, devices, endDevice, maySignOut, signIn, signOut, signOutOthers, signedOutByServer } from '../account.js'
import { passwordForm, signInForm, twoStepForm } from '../account-forms.js'
import { h } from '../dom.js'
import { appMenu } from '../menu.js'
import { loadSession, saveSession, syncedIn, syncedWhen, watchSession, watchSynced } from '../storage.js'

const root = document.getElementById('app')

// The apps: as the browser knows them, the page each is on, and its name.
const APPS = [['mysync', 'notes', 'Notes'], ['myvault', 'vault', 'Passwords'], ['mytasks', 'tasks', 'Tasks'], ['mycontacts', 'contacts', 'Contacts'], ['mybooks', 'books', 'Books'], ['myrecipes', 'recipes', 'Recipes'], ['myrepos', 'repos', 'Repos'], ['myfiles', 'files', 'Files'], ['myfinance', 'finance', 'Finance']]
const show = (...content) => root.replaceChildren(...content)

async function boot() {
  await init({ module_or_path: WASM_FILE })
  // Signed in or out on another page of the site: this one follows.
  watchSession(() => location.reload())
  const session = loadSession()
  if (session?.token) await showAccount(session)
  else showSignIn(session)
}

function showSignIn(last, notice = '') {
  applyTheme('system')
  show(signInForm({
    here: 'account',
    title: 'mysync account',
    intro: 'One account for your notes, your passwords, your tasks and your contacts. Signing in here signs you in to all of them.',
    last,
    notice,
    create: 'Your password encrypts your notes, logins, tasks and contacts on your device before they are sent. Nobody can reset it for you: if you forget it, they cannot be recovered.',
    async enter(server, username, password, code, creating) {
      const session = await (creating ? createAccount(server, username, password) : signIn(server, username, password, code))
      saveSession(session)
      await showAccount(session, creating ? 'Your account is made, and you are signed in to your notes, passwords, tasks and contacts.' : '')
    },
  }))
}

async function showAccount(session, notice = '') {
  const link = new Session(JSON.stringify(session))
  const said = h('p.said', { role: 'status' }, notice)
  const say = (text) => (said.textContent = text)
  const page = h('main.account')

  function leave(notice) {
    document.removeEventListener('visibilitychange', refreshTheme)
    link.free()
    showSignIn(session, notice)
  }

  const twoStepState = h('span.hint', {}, 'Checking…')
  const twoStepButton = h('button', { type: 'button', disabled: true }, 'Turn on…')
  const setTwoStep = (on) => {
    twoStepState.textContent = on ? 'On: signing in asks for a code from your authenticator app as well.' : 'Off: signing in asks for your password only.'
    twoStepButton.textContent = on ? 'Turn off…' : 'Turn on…'
    twoStepButton.disabled = false
    twoStepButton.onclick = () => twoStepForm({ link, parent: page, say, on, changed: setTwoStep })
  }

  // Each app syncs on its own, whenever it is open: when each last did here.
  const synced = h('span.hint.synced')
  const showSynced = () => synced.replaceChildren(...APPS.map(([app, page, name]) => {
    const at = syncedIn(app, session)
    return h('span', {}, h('a', { href: `../${page}/` }, name), at ? `: synced ${syncedWhen(at)}` : ': not synced yet')
  }))
  showSynced()

  // Everything the account keeps on the server, counted there: it cannot
  // tell a note from a login, nor either from the item an app keeps its
  // settings in, so one number for all the apps and all they keep.
  const stored = h('span.hint', {}, 'Checking…')
  const setStored = (items) => {
    stored.textContent = items === undefined ? 'This server does not say how many items it holds.'
      : `${items.toLocaleString()} ${items === 1 ? 'item' : 'items'}: your notes, passwords, tasks and contacts together, and what the apps keep with them, such as your settings and saved searches.`
  }

  // An app that has just synced may have added to the count.
  watchSynced(() => {
    showSynced()
    accountState(link).then((state) => setStored(state.items), () => {})
  })

  // Signed out by the server, here or from another device's list.
  const failed = (error) => {
    if (error?.status === 401) {
      signedOutByServer(session)
      leave('You were signed out. Sign in again.')
    } else say(error?.message || String(error))
  }

  // Every sign-in of the account, this browser's first; each of the others
  // can be ended from here.
  const deviceList = h('ul.devices', {}, h('li.hint', {}, 'Checking…'))
  const othersButton = h('button', { type: 'button', hidden: true }, 'Sign out all others')
  const when = (at) => syncedWhen(at).replace(/^at /, 'today at ')
  const setDevices = (list) => {
    // A server from before the list: the others can still be ended together.
    if (!list) {
      deviceList.replaceChildren(h('li.hint', {}, 'This server does not list sign-ins yet. For a phone that is lost or a browser left signed in, you can still end every sign-in but this one.'))
      othersButton.hidden = false
      return
    }
    othersButton.hidden = list.length < 2
    deviceList.replaceChildren(...list.map((device) => {
      const used = device.current ? 'in use now' : device.lastUsedAt ? `last used ${when(device.lastUsedAt)}` : 'not used since the server began keeping track'
      const row = h('li', {},
        h('span', {},
          h('strong', {}, device.name, device.current ? h('em', {}, 'This browser') : null),
          h('span.hint', {}, `Signed in ${when(device.signedInAt)} · ${used}`),
        ),
      )
      if (!device.current) {
        const button = h('button', { type: 'button', 'aria-label': `Sign out ${device.name}` }, 'Sign out')
        button.onclick = async () => {
          if (!confirm(`Sign out ${device.name}?\n\nIt keeps its notes, logins, tasks and contacts, and asks for your password again. This browser stays signed in.`)) return
          button.disabled = true
          try {
            await endDevice(link, device.id)
            say(`${device.name} is signed out.`)
            await showDevices()
          } catch (error) {
            button.disabled = false
            failed(error)
          }
        }
        row.append(button)
      }
      return row
    }))
  }
  const showDevices = () => devices(link).then(setDevices, (error) => {
    if (error?.status === 401) return failed(error)
    deviceList.replaceChildren(h('li.hint', {}, 'Cannot be checked right now.'))
  })

  othersButton.onclick = async () => {
    if (!confirm('Sign out every other device and browser?\n\nThey keep their notes, logins, tasks and contacts, and ask for your password again.')) return
    othersButton.disabled = true
    try {
      await signOutOthers(link)
      say('Your other devices and browsers are signed out. This one stays signed in.')
      await showDevices()
    } catch (error) {
      failed(error)
    }
    othersButton.disabled = false
  }

  const themeHint = h('span.hint', { id: 'theme-hint', role: 'status' })
  const themeHelp = 'Applies to all apps. System follows this device’s appearance.'
  const theme = h('select', { id: 'theme', 'aria-label': 'Theme', 'aria-describedby': 'theme-hint' },
    h('option', { value: 'system' }, 'System'),
    h('option', { value: 'light' }, 'Light'),
    h('option', { value: 'dark' }, 'Dark'),
  )
  // The account page has no app database. Read just this setting, including
  // before a change in case another device updated it while the page was open.
  async function syncTheme(choice) {
    const prefs = new Replica(session.masterKey, '[]')
    theme.disabled = true
    themeHint.textContent = choice ? 'Saving…' : themeHelp
    try {
      const history = await send(link.history_request(prefs.theme_id()))
      if (!page.isConnected) return
      core(() => prefs.load_theme(history))
      if (choice) {
        prefs.set_theme(choice, Date.now())
        for (let attempt = 0; prefs.unsent() && attempt < 3; attempt++) {
          const answer = await send(core(() => link.theme_sync_request(prefs)))
          if (!page.isConnected) return
          core(() => link.finish_sync(prefs, answer))
        }
        if (prefs.unsent()) throw new Error('Please try again.')
      }
      rememberTheme(session, prefs)
      themeHint.textContent = themeHelp
      if (choice) accountState(link).then((state) => setStored(state.items), () => {})
    } catch (error) {
      if (!page.isConnected) return
      applyTheme()
      themeHint.textContent = choice ? 'Could not save the theme. ' + error.message : 'Could not check the saved theme. Showing the last choice on this device.'
    } finally {
      prefs.free()
      theme.disabled = false
    }
  }
  theme.onchange = () => {
    applyTheme(theme.value)
    syncTheme(theme.value)
  }
  function refreshTheme() {
    if (!document.hidden && !theme.disabled) syncTheme()
  }

  page.append(
    h('h1', {}, 'mysync account'),
    h('p.who', {}, 'Signed in as ', h('strong', {}, session.username), ' on ', new URL(session.server).host, '.'),
    h('section', {}, h('span', {}, h('strong', {}, 'Theme'), themeHint), theme),
    h('section', {},
      h('span', {}, h('strong', {}, 'Password'), h('span.hint', {}, 'The one password for your notes, your passwords, your tasks and your contacts. Changing it signs your other devices out.')),
      h('button', { type: 'button', onclick: () => passwordForm({ link, parent: page, say }) }, 'Change…'),
    ),
    h('section', {}, h('span', {}, h('strong', {}, 'Two-step sign-in'), twoStepState), twoStepButton),
    h('section', {}, h('span', {}, h('strong', {}, 'This browser'), synced)),
    h('section', {}, h('span', {}, h('strong', {}, 'On the server'), stored)),
    h('section.signed-in', {},
      h('span', {}, h('strong', {}, 'Signed in'), h('span.hint', {}, 'Every device and browser signed in to your account. Sign out a phone that is lost or a browser you no longer use. If someone may know your password, change it instead.')),
      deviceList,
      othersButton,
    ),
    said,
    h('footer', {},
      h('button', { type: 'button', onclick: async (event) => { if (!maySignOut()) return; event.target.disabled = true; await signOut(session, link); leave() } }, 'Sign out'),
    ),
    appMenu('account'),
  )
  show(page)
  applyTheme()
  document.addEventListener('visibilitychange', refreshTheme)
  syncTheme()
  try {
    const state = await accountState(link)
    setTwoStep(state.twoStep)
    setStored(state.items)
    await showDevices()
  } catch (error) {
    if (error?.status === 401) {
      signedOutByServer(session)
      return leave('You were signed out. Sign in again.')
    }
    twoStepState.textContent = error?.message || String(error)
    stored.textContent = 'Cannot be checked right now.'
  }
}

boot().catch((error) => show(h('p.loading', {}, error?.message || String(error))))
