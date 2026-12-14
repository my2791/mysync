import { locked_logout_request } from '../core/mysync_core.js'
import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { send } from '../api.js'
import { h, saveJson } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { saveSession, setUnsent } from '../storage.js'
import { claimTab, releaseTab } from '../tab.js'
import { updateNotice } from '../update.js'
import { Vault, generatePassword, generateSshKey, loginDetails, readLogins, totpCode } from './vault.js'

// What an earlier version kept, when the vault had a sign-in of its own.
const LOCKED = 'myvault.locked'
const CLEAR_CLIPBOARD_AFTER = 30 * 1000

/** What the vault keeps, and what each is called. */
const KINDS = { login: 'login', card: 'card', identity: 'identity', note: 'note', ssh: 'SSH key', passkey: 'passkey' }
/** The same, of many: what the sidebar calls each type, in the order it lists them. */
const KIND_NAMES = { login: 'Logins', card: 'Cards', identity: 'Identities', note: 'Notes', ssh: 'SSH keys', passkey: 'Passkeys' }
/** What can be added by hand. A passkey cannot: its site makes it, on an iPhone or iPad. */
const TYPED_KINDS = Object.entries(KINDS).filter(([kind]) => kind !== 'passkey')

// An earlier version's own sign-in is ended; the site's is used from now on.
function endOldSignIn() {
  const old = localStorage.getItem(LOCKED)
  if (!old) return
  localStorage.removeItem(LOCKED)
  try {
    if (JSON.parse(old).token) send(locked_logout_request(old))
  } catch {}
}

/** A password field that the browser's own password manager leaves alone. */
const secretInput = (props = {}) => h('input', { type: 'password', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', 'data-1p-ignore': true, 'data-lpignore': 'true', ...props })

function showSignIn(last, notice = '') {
  show(signInForm({
    here: 'vault',
    title: 'myvault',
    intro: 'Your passwords, kept in your mysync account. Sign in with the same server, username and password as for your notes.',
    last,
    notice,
    async enter(server, username, password, code) {
      const session = await signIn(server, username, password, code)
      saveSession(session)
      await openVault(session)
    },
  }))
}

async function openVault(session) {
  const { records, model: vault } = await openStored(Vault, session, 'myvault', 'logins')

  let openId = null
  /** The report that is open in place of a login, if one is: its id. */
  let openReport = null
  let inBin = false
  /** The one type the list is narrowed to, if it is: a key of KINDS. */
  let kindShown = null
  /** While a login is being written: `{ id }`, the id null for a new one. */
  let editing = null
  vault.hasDraft = () => editing?.changed?.() ?? false
  // A login that is being typed and not yet saved counts as unsent too, so
  // that signing out elsewhere on the site warns about it.
  const tellUnsent = () => setUnsent('myvault', vault.unsent + (editing?.changed?.() ? 1 : 0))
  let revealed = false
  let codeTimer = null

  const status = statusButton(vault)
  const search = h('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search logins', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', oninput: () => renderList() })
  const list = h('ul.notes')
  /** The types of item, over the list: each narrows the list to its own. */
  const types = h('nav.types', { 'aria-label': 'Item types' })
  /** The reports, under the logins: each opens in the pane. */
  const reports = h('nav.reports', { 'aria-label': 'Reports' })
  const banner = h('div.banner.hidden')
  const toast = h('div.toast.hidden', { role: 'status' })
  const body = h('div.login')
  const editButton = h('button', { type: 'button', onclick: () => edit(openId) }, 'Edit')
  const historyButton = h('button', { type: 'button', onclick: () => showHistory() }, 'History')
  const deleteButton = h('button.danger', { type: 'button', onclick: () => deleteOpen() }, 'Delete')
  const empty = h('div.empty', {}, h('p', {}, 'No login selected.'), h('button.primary', { type: 'button', onclick: () => edit(null) }, 'New login'))
  const pane = h('main.pane', {},
    h('header.bar', {},
      h('button.back', { type: 'button', 'aria-label': 'Back to the list', onclick: () => select(null) }, '‹ Logins'),
      h('span.spacer'),
      editButton,
      historyButton,
      deleteButton,
    ),
    banner,
    body,
  )
  const shell = h('div.shell', {},
    h('aside.sidebar', {},
      updateNotice('myvault', async () => { if (editing) stopEditing(); await vault.writes }),
      h('header.bar', {}, search, h('button.primary', { type: 'button', onclick: () => edit(null, kindShown && kindShown !== 'passkey' ? kindShown : 'login') }, 'New login')),
      types,
      list,
      reports,
      appMenu('vault'),
      h('footer.bar', {}, status, h('span.spacer'), h('button.link', { type: 'button', onclick: () => showSettings() }, 'Settings')),
    ),
    pane,
    empty,
    toast,
  )

  function renderList() {
    // How many there are of each type: of everything, whatever is searched for.
    const counts = {}
    const all = inBin ? [] : vault.logins()
    for (const login of all) counts[login.kind] = (counts[login.kind] ?? 0) + 1
    if (kindShown && !counts[kindShown]) kindShown = null
    const found = inBin ? vault.loginBin() : vault.logins(search.value)
    const logins = inBin || !kindShown ? found : found.filter((login) => login.kind === kindShown)
    // Only the types there is something of; with one type alone there is nothing to choose.
    const present = Object.keys(KIND_NAMES).filter((kind) => counts[kind])
    types.classList.toggle('hidden', inBin || present.length < 2)
    const type = (kind, name, count) =>
      h('button', { type: 'button', class: kind === kindShown ? 'selected' : '', 'aria-pressed': String(kind === kindShown), onclick: () => showKind(kind) },
        h('span', {}, name), h('span.spacer'), h('span.count', {}, String(count)))
    types.replaceChildren(h('strong', {}, 'Types'), type(null, 'All items', all.length), ...present.map((kind) => type(kind, KIND_NAMES[kind], counts[kind])))
    const binned = inBin ? logins.length : vault.loginBin().length
    const items = logins.map((login) =>
      h('li', { class: login.id === openId ? 'selected' : '' },
        h('button', { type: 'button', onclick: () => select(login.id) },
          h('span.title', {}, login.conflictOf && h('span.badge', {}, 'Conflict copy'), login.title),
          h('span.meta', {}, login.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), login.subtitle || (login.kind === 'note' ? 'Note' : login.kind === 'ssh' ? 'SSH key' : ' ')),
        ),
      ),
    )
    if (inBin) {
      items.unshift(h('li.bin-head', {}, h('strong', {}, 'Bin'), h('span.spacer'),
        h('button', { type: 'button', onclick: () => { inBin = false; select(null) } }, 'All logins'),
        h('button.danger', { type: 'button', disabled: !logins.length, onclick: () => emptyBin() }, 'Empty bin')))
    }
    if (!logins.length) items.push(h('li.none', {}, inBin ? 'The bin is empty.' : search.value.trim() ? (kindShown ? `No ${KINDS[kindShown]} matches.` : 'No login matches.') : vault.fetching ? 'Fetching your logins…' : 'No logins yet.'))
    if (!inBin && binned) items.push(h('li.more', {}, h('button', { type: 'button', onclick: () => { inBin = true; search.value = ''; select(null) } }, `Bin (${binned})`)))
    list.replaceChildren(...items)
    reports.replaceChildren(h('strong', {}, 'Reports'), ...vault.reports().map((report) =>
      h('button', { type: 'button', class: report.id === openReport ? 'selected' : '', title: report.summary, onclick: () => showReport(report.id) },
        h('span', {}, report.title), h('span.spacer'), report.groups.length ? h('span.badge', {}, String(report.groups.length)) : null),
    ))
  }

  function renderBanner() {
    const login = vault.login(openId)
    const viewing = !!login && !editing
    editButton.classList.toggle('hidden', !viewing || !!login.trashedAt)
    historyButton.classList.toggle('hidden', !viewing)
    deleteButton.classList.toggle('hidden', !viewing || !!login.trashedAt)
    banner.classList.toggle('hidden', !login || (!login.conflictOf && !login.trashedAt))
    if (login?.trashedAt) {
      banner.replaceChildren(h('strong', {}, 'In the bin. '), 'This login was deleted; it is kept until the bin is emptied. ',
        h('button.link', { type: 'button', onclick: () => restoreOpen() }, 'Restore'))
    } else if (login?.conflictOf) {
      const original = vault.login(login.conflictOf)
      banner.replaceChildren(
        h('strong', {}, 'Conflict copy. '),
        'This login was changed on two devices at once and the changes could not be combined. This is the version from this device; ',
        original ? h('button.link', { type: 'button', onclick: () => select(original.id) }, `“${original.title}”`) : 'the other login',
        ' has the other one. Keep the one that works, then delete the other.',
      )
    }
  }

  /** One line of a login: what it is, its value, and what can be done with it. */
  const row = (label, value, ...actions) => h('div.row', {}, h('div.cell', {}, h('span.label', {}, label), value), ...actions)
  const copyButton = (what, text, secret = false) => h('button', { type: 'button', 'aria-label': `Copy ${what}`, onclick: () => copy(what, typeof text === 'function' ? text() : text, secret) }, 'Copy')

  /** The fields of a login, to read: used for the open login and for a version from its history. */
  function fields(login, { live }) {
    const rows = []
    // A passkey signs in where the system asks the vault for it; a browser cannot from here.
    if (login.kind === 'passkey') rows.push(row('Passkey', h('span.value', {}, 'Signs you in to this site without a password, on an iPhone or iPad where myvault fills in passwords. It cannot be used from this page.')))
    // An SSH key's server: opened in an SSH app if this device has one, and
    // the command for a terminal is copied as well, for when it has none.
    if (login.command && live) {
      const connect = h('a.button.primary', { href: login.link, onclick: () => copy('command', login.command, false, 'Opening your SSH app. If nothing opens, paste the command in a terminal: it has been copied.') }, 'Connect')
      rows.push(row('Connect', h('span.value.command', {}, login.command), connect, copyButton('command', login.command)))
    }
    if (login.username) rows.push(row('Username', h('span.value', {}, login.username), copyButton('username', login.username)))
    if (login.email) rows.push(row('Email', h('span.value', {}, login.email), copyButton('email', login.email)))
    if (login.phone) rows.push(row('Phone', h('span.value', {}, login.phone), copyButton('phone', login.phone)))
    if (login.password) {
      const value = h('span.value.secret-text', {}, revealed && live ? login.password : '••••••••••')
      const toggle = h('button', { type: 'button', onclick: () => {
        const shown = toggle.textContent === 'Hide'
        if (live) revealed = !shown
        value.textContent = shown ? '••••••••••' : login.password
        toggle.textContent = shown ? 'Show' : 'Hide'
      } }, revealed && live ? 'Hide' : 'Show')
      rows.push(row('Password', value, toggle, copyButton('password', login.password, true)))
    }
    if (login.totp && live) {
      const value = h('span.value.code')
      const left = h('span.left')
      const tick = () => {
        const now = totpCode(login.totp)
        value.textContent = now ? now.code.replace(/^(...)(...)$/, '$1 $2') : 'The key cannot be read'
        left.textContent = now ? `${now.secondsLeft} s` : ''
      }
      tick()
      codeTimer = setInterval(tick, 1000)
      rows.push(row('One-time code', value, left, copyButton('one-time code', () => totpCode(login.totp)?.code || '', true)))
    } else if (login.totp) {
      rows.push(row('One-time codes', h('span.value', {}, 'Has a key for one-time codes')))
    }
    if (login.url) {
      const value = login.link ? h('a.value', { href: login.link, target: '_blank', rel: 'noopener noreferrer' }, login.url) : h('span.value', {}, login.url)
      rows.push(row('Website', value, copyButton('website', login.url)))
    }
    // The lines of a card, an identity or an SSH key: what they are called is the core's to say.
    for (const detail of login.details.filter((detail) => detail.value)) {
      const what = detail.label.toLowerCase()
      if (detail.secret) {
        const value = h(detail.long ? 'span.value.secret-text.long' : 'span.value.secret-text', {}, '••••••••••')
        const toggle = h('button', { type: 'button', 'aria-label': `Show ${what}`, onclick: () => {
          const shown = toggle.textContent === 'Hide'
          value.textContent = shown ? '••••••••••' : detail.value
          toggle.textContent = shown ? 'Show' : 'Hide'
        } }, 'Show')
        rows.push(row(detail.label, value, toggle, copyButton(what, detail.value, true)))
      } else {
        rows.push(row(detail.label, h('span.value', {}, detail.value), copyButton(what, detail.value)))
      }
    }
    if (login.notes) rows.push(row('Notes', h('span.value', {}, login.notes)))
    if (!rows.length) rows.push(h('p.hint', {}, 'Nothing is filled in.'))
    return h('div.rows', {}, rows)
  }

  function renderBody() {
    clearInterval(codeTimer)
    renderBanner()
    if (editing) return
    if (openReport) return renderReport()
    const login = vault.login(openId)
    if (!login) return body.replaceChildren()
    body.replaceChildren(
      h('h2', {}, login.title),
      fields(login, { live: true }),
      h('p.when', {}, `Changed ${new Date(login.updatedAt).toLocaleString()}`),
    )
  }

  /** Narrows the list to one type; `kind` is null for all of them. What is open stays open. */
  function showKind(kind) {
    kindShown = kind
    inBin = false
    renderList()
  }

  function select(id) {
    if (editing) stopEditing()
    openId = vault.login(id) ? id : null
    // What is opened is in the list: one of another type than the list shows ends the narrowing.
    if (openId && kindShown && vault.login(openId).kind !== kindShown && !vault.login(openId).trashedAt) kindShown = null
    openReport = null
    revealed = false
    shell.dataset.open = openId ? 'note' : 'list'
    renderList()
    renderBody()
  }

  /**
   * The form a login is written in; `id` is null for a new one, which is of
   * `kind` and starts with what `carried` has of a form of another kind.
   */
  function edit(id, kind = 'login', carried = {}) {
    if (editing) stopEditing()
    clearInterval(codeTimer)
    const login = vault.login(id) ?? carried
    kind = (login.kind ?? kind) in KINDS ? login.kind ?? kind : 'login'
    const isLogin = kind === 'login'
    openId = vault.login(id) ? id : null
    openReport = null
    editing = { id: openId }
    inBin = false
    const input = (name, props = {}) => h('input', { type: 'text', name, autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', 'data-1p-ignore': true, 'data-lpignore': 'true', value: login[name] ?? '', ...props })
    const name = input('name', { placeholder: 'Such as the name of the site', autocapitalize: 'sentences', maxlength: '200' })
    const username = input('username')
    const email = input('email', { inputmode: 'email' })
    const phone = input('phone', { inputmode: 'tel' })
    const password = secretInput({ name: 'password', class: 'secret-input', value: login.password ?? '' })
    const url = input('url', { inputmode: 'url', placeholder: 'example.org' })
    const totp = input('totp', { class: 'secret-input', placeholder: 'Leave empty if the site has none' })
    const notes = h('textarea', { name: 'notes', rows: isLogin ? '4' : '8' }, login.notes ?? '')
    // The lines of a card or an identity, as the core lists them.
    const details = (login.details ?? loginDetails(kind)).map((detail) => ({
      key: detail.key,
      label: detail.label,
      input: detail.long
        ? h('textarea', { name: detail.key, rows: '7', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', 'data-1p-ignore': true, 'data-lpignore': 'true', class: detail.secret ? 'secret-input' : '' }, detail.value)
        : h('input', { type: 'text', name: detail.key, autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', 'data-1p-ignore': true, 'data-lpignore': 'true', class: detail.secret ? 'secret-input' : '', value: detail.value, ...(detail.key === 'port' ? { inputmode: 'numeric', placeholder: '22' } : {}), ...(detail.key === 'hostKey' ? { placeholder: 'The iPhone app fills this in the first time it connects' } : {}), ...(/^passport(Issued|Expires)$/.test(detail.key) ? { placeholder: 'Such as 2031-04-30' } : {}) }),
    }))
    const line = (key) => details.find((detail) => detail.key === key)?.input
    // An SSH key is made here or taken from a file; the public key of one
    // that is pasted or chosen is filled in when it is saved.
    const keyFile = h('input.hidden', { type: 'file', 'aria-label': 'Private key file', onchange: async () => {
      const [file] = keyFile.files
      keyFile.value = ''
      if (!file) return
      if (file.size > 64 * 1024) return void (message.textContent = 'This file is too large to be a private key.')
      const text = await file.text()
      if (/PRIVATE KEY-----/.test(text)) {
        line('privateKey').value = text
        line('publicKey').value = ''
        message.textContent = ''
      } else {
        message.textContent = text.trimStart().startsWith('ssh-') || text.trimStart().startsWith('ecdsa-')
          ? 'This is a public key. Choose the private key: the file of the same name without “.pub”.'
          : 'This file is not a private key.'
      }
      tellUnsent()
    } })
    const makeKey = () => {
      if (line('privateKey').value.trim() && !confirm('Replace the key in this form with a new one?\n\nServers that know the old public key will not accept the new one.')) return
      const at = [line('sshUsername').value.trim(), line('host').value.trim()].filter(Boolean).join('@')
      const pair = generateSshKey(at || name.value.trim())
      line('privateKey').value = pair.privateKey
      line('publicKey').value = pair.publicKey
      message.textContent = ''
    }
    const keyTools = kind !== 'ssh' ? [] : [
      h('div.make', {}, h('button', { type: 'button', onclick: makeKey }, 'Make a new key pair'), h('button', { type: 'button', onclick: () => keyFile.click() }, 'Choose a key file…'), keyFile),
      h('span.hint', {}, 'A new pair is Ed25519. For a key you already have, choose its private key file or paste it: its public key is filled in when you save. Add the public key to the server’s authorized_keys.'),
    ]
    // What a new one is, is chosen in the form; the name and the notes stay.
    const kindPicker = h('select', { name: 'kind', 'aria-label': 'What to add', onchange: () => {
      editing = null
      edit(null, kindPicker.value, { name: name.value, notes: notes.value })
    } }, TYPED_KINDS.map(([each, called]) => h('option', { value: each, selected: each === kind }, called[0].toUpperCase() + called.slice(1))))
    const message = h('p.message', { role: 'status' })
    const showButton = h('button', { type: 'button', onclick: () => reveal(password.type === 'password') }, 'Show')
    const reveal = (on) => {
      password.type = on ? 'text' : 'password'
      showButton.textContent = on ? 'Hide' : 'Show'
    }
    const length = h('input', { type: 'number', min: '8', max: '128', value: '20', 'aria-label': 'Length' })
    const check = (label) => {
      const box = h('input', { type: 'checkbox' })
      box.checked = true
      return [box, h('label', {}, box, label)]
    }
    const [upper, upperRow] = check('Capitals')
    const [digits, digitsRow] = check('Digits')
    const [symbols, symbolsRow] = check('Symbols')
    const make = () => {
      password.value = generatePassword({ length: Number(length.value) || 20, upper: upper.checked, digits: digits.checked, symbols: symbols.checked })
      reveal(true)
    }
    const typed = () => ({ kind, name: name.value, username: username.value, email: email.value, phone: phone.value, password: password.value, url: url.value, totp: totp.value, notes: notes.value, details: details.map(({ key, input }) => ({ key, value: input.value })) })
    const before = JSON.stringify({ ...typed(), name: vault.login(id)?.name ?? '', notes: vault.login(id)?.notes ?? '' })
    editing.changed = () => JSON.stringify(typed()) !== before
    // Writes what is in the form. `forced` is for when the form is about to
    // go without the user's say (the page closes, the site is signed out): then a
    // key for one-time codes that cannot be read is kept in the notes
    // instead of holding everything else back.
    editing.save = (forced = false) => {
      let values = typed()
      try {
        return vault.saveLogin(editing.id, values)
      } catch (error) {
        if (!forced) throw error
        values = { ...values, totp: '', notes: `${values.notes}\n\nKey for one-time codes, as typed: ${values.totp}`.trim() }
        return vault.saveLogin(editing.id, values)
      }
    }
    const onsubmit = (event) => {
      event.preventDefault()
      try {
        const saved = editing.save()
        editing = null
        select(saved)
      } catch (error) {
        message.textContent = error?.message || String(error)
      }
    }
    const cancel = () => {
      if (editing.changed() && !confirm('Discard what you typed?')) return
      editing = null
      tellUnsent()
      select(openId)
    }
    shell.dataset.open = 'note'
    renderList()
    renderBanner()
    body.replaceChildren(
      h('form.edit', { onsubmit, autocomplete: 'off', oninput: tellUnsent, onclick: tellUnsent },
        h('h2', {}, `${openId ? 'Edit' : 'New'} ${KINDS[kind]}`),
        openId ? null : h('label', {}, 'Type', kindPicker),
        h('label', {}, 'Name', name),
        ...(isLogin ? [
          h('label', {}, 'Username', username),
          h('label', {}, 'Email', email),
          h('label', {}, 'Phone', phone),
          h('label', {}, 'Password', h('span.with-button', {}, password, showButton)),
          h('div.make', {}, h('button', { type: 'button', onclick: make }, 'Make one up'), h('label', {}, 'Length', length), upperRow, digitsRow, symbolsRow),
          h('label', {}, 'Website', url),
          h('label', {}, 'Key for one-time codes', totp, h('span.hint', {}, 'The key a site shows when you set up an authenticator app (next to the QR code), or an address that starts with otpauth://.')),
        ] : details.map(({ label, input }) => h('label', {}, label, input))),
        ...keyTools,
        h('label', {}, 'Notes', notes),
        message,
        h('div.actions', {}, h('button', { type: 'button', onclick: cancel }, 'Cancel'), h('button.primary', { type: 'submit' }, 'Save')),
      ),
    )
    ;(openId && isLogin ? password : name).focus()
  }

  /** Leaves the form; what was typed is kept, as an edit must never be lost. */
  function stopEditing() {
    const form = editing
    if (form?.changed()) {
      try {
        openId = form.save(true)
      } catch {}
    }
    editing = null
    tellUnsent()
  }

  function deleteOpen() {
    const login = vault.login(openId)
    if (!login) return
    vault.trashLogin(openId)
    say(vault.login(openId) ? `“${login.title}” is in the bin.` : 'Deleted.')
    select(null)
  }

  function restoreOpen() {
    vault.restoreLogin(openId)
    inBin = false
    select(openId)
  }

  function emptyBin() {
    const n = vault.loginBin().length
    if (!n || !confirm(`Delete ${howMany(n)} for good?\n\nThis cannot be undone.`)) return
    vault.emptyLoginBin()
    inBin = false
    select(null)
    say(`${howMany(n)} deleted for good.`)
  }

  let clipboardTimer = null
  /** Counts what was copied, so that clearing takes off the secret it was set for and nothing copied later. */
  let copies = 0
  /** Which copy put a secret on the clipboard that is still to be taken off; 0 when there is none. */
  let secretCopy = 0
  const clearOnFocus = () => clearClipboard()
  /**
   * Copies. A password or a code is taken off the clipboard again after half
   * a minute, as long as the page is open: once it is closed or reloaded it
   * can no longer reach the clipboard, so the message does not promise more.
   */
  async function copy(what, text, secret, said = '') {
    try {
      await navigator.clipboard.writeText(text)
    } catch (error) {
      say(`Copying did not work (${error?.message || error}).`)
      return
    }
    clearTimeout(clipboardTimer)
    window.removeEventListener('focus', clearOnFocus)
    const copied = ++copies
    secretCopy = secret ? copied : 0
    clipboardTimer = secret ? setTimeout(() => clearClipboard(copied), CLEAR_CLIPBOARD_AFTER) : null
    const name = what[0].toUpperCase() + what.slice(1)
    say(said || (secret ? `${name} copied. It is cleared from the clipboard in 30 seconds while this page stays open.` : `${name} copied.`))
  }
  /** Takes a copied secret off the clipboard, unless something was copied after it. Done when it has, or cannot. */
  async function clearClipboard(copied = secretCopy) {
    if (!copied || copied !== secretCopy) return
    clearTimeout(clipboardTimer)
    clipboardTimer = null
    try {
      await navigator.clipboard.writeText('')
    } catch {
      if (copied !== secretCopy) return
      if (document.hasFocus()) {
        // Not for want of the focus: some browsers let a page write to the
        // clipboard only in answer to a click. Better said than left unsaid.
        secretCopy = 0
        say('The clipboard could not be cleared in this browser. Copy something else to replace what was copied.')
      } else {
        // A page may only write to the clipboard while it has the focus: when it next does.
        window.addEventListener('focus', clearOnFocus, { once: true })
      }
      return
    }
    if (copied === secretCopy) secretCopy = 0
  }

  async function showHistory() {
    const id = openId
    if (!id) return
    const dialog = h('dialog.history')
    const close = () => dialog.remove()
    dialog.append(h('header.bar', {}, h('strong', {}, 'History'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')), h('p.hint', {}, 'Loading…'))
    shell.append(dialog)
    dialog.showModal()
    dialog.addEventListener('close', close)
    try {
      const versions = await vault.loginHistory(id)
      const preview = h('div.preview')
      const restore = h('button.primary', { type: 'button', disabled: true }, 'Restore this version')
      let chosen = null
      restore.addEventListener('click', () => {
        if (!chosen || openId !== id) return
        vault.revertLogin(id, chosen)
        close()
        select(id)
        say('The login is as it was in that version.')
      })
      const items = versions.map((version) =>
        h('li', {},
          h('button', { type: 'button', onclick: (event) => {
            chosen = version.login
            preview.replaceChildren(
              ...(version.login
                ? [h('div.title', {}, version.login.title), fields(version.login, { live: false })]
                : [h('p.hint', {}, version.deleted ? 'The login was deleted here.' : 'This version cannot be read.')]),
            )
            restore.disabled = !version.login
            for (const item of items) item.classList.toggle('selected', item === event.currentTarget.parentElement)
          } }, h('span', {}, new Date(version.at).toLocaleString()), h('span.what', {}, version.what)),
        ),
      )
      dialog.lastChild.replaceWith(
        versions.length
          ? h('div.versions', {}, h('ul', {}, items), h('div.detail', {}, preview, restore))
          : h('p.hint', {}, 'This login has not reached the server yet.'),
      )
    } catch (error) {
      dialog.lastChild.textContent = `The history could not be loaded: ${error.message}`
    }
  }

  /** What one report found, in the pane where a login would be; `id` is the report's. */
  function showReport(id) {
    if (editing) stopEditing()
    openId = null
    openReport = id
    inBin = false
    revealed = false
    shell.dataset.open = 'note'
    renderList()
    renderBody()
  }

  function renderReport() {
    const report = vault.reports().find((report) => report.id === openReport)
    if (!report) return select(null)
    body.replaceChildren(
      h('h2', {}, report.title),
      h('div.report', {},
        h('p.hint', {}, report.about, ' Worked out in this browser; nothing about your logins is sent anywhere.'),
        h('p', {}, report.summary),
        ...report.groups.map((group) =>
          h('section.found', {},
            h('strong', {}, group.title),
            h('span.hint', {}, group.detail),
            h('ul', {}, group.logins.map((login) =>
              h('li', {}, h('button', { type: 'button', onclick: () => { search.value = ''; select(login.id) } },
                h('span.title', {}, login.conflictOf && h('span.badge', {}, 'Conflict copy'), login.title),
                h('span.meta', {}, [login.account, login.host].filter(Boolean).join(' · ') || ' '),
              )),
            )),
          ),
        ),
      ),
    )
  }

  function showSettings() {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const picker = h('input.hidden', { type: 'file', 'aria-label': 'File of logins', accept: '.csv,.json,text/csv,application/json', onchange: () => { const [file] = picker.files; close(); if (file) showImport(file) } })
    dialog.append(
      picker,
      h('header.bar', {}, h('strong', {}, 'Settings'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {},
        h('div.option', {}, h('span', {}, h('strong', {}, 'Import logins'), h('span.hint', {}, 'From Bitwarden (.json or .csv, not encrypted), 1Password, Chrome, Firefox or Safari (.csv). Bitwarden’s .json brings its cards, identities, notes, SSH keys and passkeys too. Delete the file afterwards: it is not encrypted.'))),
        h('button', { type: 'button', onclick: () => picker.click() }, 'Choose a file…'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Export all logins'), h('span.hint', {}, 'A .csv file that other password managers can read. Every password is in it, readable by anyone who opens it. Cards, identities and SSH keys are written as notes; passkeys are left out.'))),
        h('button', { type: 'button', onclick: () => { close(); exportLogins() } }, 'Export…'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Full vault as JSON'), h('span.hint', {}, 'Readable in a text editor. Includes all active entries, even passkey private keys, SSH keys and one-time code secrets.'))),
        h('button', { type: 'button', onclick: () => {
          if (!confirm('Export the vault without encryption? Anyone with this file can read your passwords and use your passkeys, SSH private keys and one-time code secrets.')) return
          saveJson('myvault', vault.replica.export_vault_json())
          close()
          say('Exported the vault. Keep the unencrypted JSON file somewhere safe.')
        } }, 'Save vault JSON…'),
        h('hr'),
        accountSetting(),
        h('hr'),
        h('p.hint', {}, 'The vault opens with the site\'s sign-in, the same as your notes: sign out when you leave a browser that is not yours.'),
        h('hr'),
        h('p.hint', {}, 'Signed in as ', h('strong', {}, session.username), ' on ', new URL(session.server).host),
      ),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
  }

  /** Reads a file of logins, says what is in it, and imports it once that is confirmed. */
  async function showImport(file) {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const content = h('div.body', {}, h('p.hint', {}, 'Reading the file…'))
    dialog.append(h('header.bar', {}, h('strong', {}, 'Import logins'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')), content)
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    let read
    try {
      read = readLogins(new Uint8Array(await file.arrayBuffer()))
    } catch (error) {
      content.replaceChildren(h('p.message', {}, error?.message || String(error)))
      return
    }
    const summary = vault.loginImportSummary(read)
    const go = h('button.primary', { type: 'button', disabled: !summary.fresh, onclick: () => {
      const added = vault.importLogins(read)
      read.free()
      close()
      renderList()
      say(`${added} ${added === 1 ? 'item' : 'items'} imported. Delete the file now: it is not encrypted.`)
    } }, summary.action)
    content.replaceChildren(
      h('p', {}, summary.headline),
      summary.facts.length ? h('ul.import-facts', {}, summary.facts.map((fact) => h('li', {}, fact))) : null,
      go,
    )
  }

  function exportLogins() {
    const n = vault.logins().length
    if (!confirm(`Export ${howMany(n)} to a file?\n\nThe file is not encrypted: anyone who can open it can read every password. Keep it somewhere safe and delete it when you are done.`)) return
    const file = new Blob([vault.exportCsv()], { type: 'text/csv' })
    const link = h('a', { href: URL.createObjectURL(file), download: `myvault-logins-${new Date().toISOString().slice(0, 10)}.csv` })
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 60000)
    say(`Exported ${howMany(n)}. The file is not encrypted: keep it somewhere safe.`)
  }

  let toastTimer = null
  function say(text) {
    toast.textContent = text
    toast.classList.remove('hidden')
    clearTimeout(toastTimer)
    toastTimer = setTimeout(() => toast.classList.add('hidden'), 8000)
  }

  /** Stops the work on the logins and waits until all of it is stored. */
  async function shut() {
    await clearClipboard()
    if (editing) stopEditing()
    vault.stop()
    releaseTab()
    await vault.writes
    records.close()
  }

  vault.addEventListener('change', () => { renderList(); tellUnsent(); if (openReport && !editing) renderBody() })
  vault.addEventListener('status', () => tellUnsent())
  vault.addEventListener('fetching', () => renderList())
  vault.addEventListener('synced', ({ detail: outcome }) => {
    if (openId && !vault.login(openId)) {
      // Deleted on another device.
      editing = null
      select(null)
    } else {
      renderList()
      if (!editing && (openReport || outcome.changed.includes(openId))) renderBody()
    }
    if (outcome.login_notice) say(outcome.login_notice)
  })
  vault.addEventListener('signedout', async () => {
    // The session ended on the server, as it does when the password is
    // changed. The logins stay in this browser, unsent changes included,
    // and sync again after signing in.
    await shut()
    leaveSignedOut('myvault', session)
  })
  // Leaving the page: the last chance to clear a copied secret, and not one a
  // browser has to grant. (Not when the page is merely hidden: that is when
  // what was copied is being pasted somewhere else.)
  window.addEventListener('pagehide', () => { if (editing) stopEditing(); clearClipboard() })

  claimTab(session, async () => {
    await shut()
    showTakenOver('myvault')
  }, 'myvault')

  show(shell)
  select(null)
  vault.start()
  // For tests and for debugging in the console.
  window.myvault = { vault, clearClipboard }
}

const howMany = (n) => `${n} login${n === 1 ? '' : 's'}`

startApp({ app: 'myvault', open: openVault, signIn: showSignIn, before: endOldSignIn })
