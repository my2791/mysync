// The forms of an account: signing in, and changing its password and its
// two-step sign-in. The apps and the account page all show these. What a password must be, and every request, is the core's.

import { new_password_problem } from './core/mysync_core.js'
import qrcode from 'qrcode-generator'
import { changePassword, registrationOpen, twoStepDisable, twoStepEnable, twoStepSetup } from './account.js'
import { serverUrl } from './api.js'
import { h } from './dom.js'
import { appMenu } from './menu.js'

/** A field for the six digits an authenticator app shows. */
function codeInput() {
  return h('input', { type: 'text', name: 'code', inputmode: 'numeric', autocomplete: 'one-time-code', maxlength: '7', placeholder: '123456', autocapitalize: 'none', spellcheck: 'false' })
}

/**
 * The sign-in screen. `enter(server, username, password, code, creating)`
 * signs in, or creates the account, and opens the app; what it throws is
 * told here. `last` is `{ server, username }` to start with. With `create`
 * (the warning to show with it), an account can be made where the server
 * takes new ones. `here` is the app, for the menu.
 */
export function signInForm({ here, title, intro = '', last, notice = '', create = '', enter }) {
  let creating = false
  const server = h('input', { type: 'url', name: 'server', inputmode: 'url', autocapitalize: 'none', spellcheck: 'false', required: true, placeholder: 'https://sync.example.org', value: last?.server || DEFAULT_SERVER })
  const name = h('input', { type: 'text', name: 'username', autocomplete: 'username', autocapitalize: 'none', spellcheck: 'false', required: true, value: last?.username || '' })
  const password = h('input', { type: 'password', name: 'password', autocomplete: 'current-password', required: true })
  const repeat = h('input', { type: 'password', name: 'repeat', autocomplete: 'new-password' })
  const repeatRow = h('label.hidden', {}, 'Repeat password', repeat)
  const code = codeInput()
  const codeRow = h('label.hidden', {}, 'Code from your authenticator app', code)
  const warning = h('p.hint.hidden', {}, create)
  const message = h('p.message', { role: 'status' }, notice)
  const submit = h('button.primary', { type: 'submit' }, 'Sign in')
  const toggle = h('button.link.hidden', { type: 'button', onclick: () => setMode(!creating) }, 'Create an account')

  // Offer to create an account only where the server accepts one.
  async function checkServer() {
    if (!create) return
    const url = serverUrl(server.value)
    const open = await registrationOpen(url).catch(() => false)
    if (url !== serverUrl(server.value)) return
    toggle.classList.toggle('hidden', !open)
    if (!open && creating) setMode(false)
  }
  server.addEventListener('change', checkServer)

  function setMode(next) {
    creating = next
    repeatRow.classList.toggle('hidden', !creating)
    warning.classList.toggle('hidden', !creating)
    repeat.required = creating
    password.autocomplete = creating ? 'new-password' : 'current-password'
    submit.textContent = creating ? 'Create account' : 'Sign in'
    toggle.textContent = creating ? 'I already have an account' : 'Create an account'
    message.textContent = ''
  }

  async function onsubmit(event) {
    event.preventDefault()
    const problem = creating && new_password_problem(password.value, repeat.value)
    if (problem) {
      message.textContent = problem
      return
    }
    submit.disabled = true
    message.textContent = creating ? 'Creating your keys…' : 'Signing in…'
    try {
      await enter(serverUrl(server.value), name.value, password.value, code.value, creating)
    } catch (error) {
      submit.disabled = false
      if (error?.data?.code_required || error?.data?.wrong_code) {
        // The password was right; what is missing is the second step.
        codeRow.classList.remove('hidden')
        message.textContent = error.data.wrong_code ? 'That code is not right, or was used already. Wait for the next one.' : 'Enter the code from your authenticator app.'
        code.value = ''
        code.focus()
        return
      }
      codeRow.classList.add('hidden')
      message.textContent = error?.status === 401 || /wrong password/i.test(error?.message) ? 'Wrong username or password.' : error?.message || String(error)
    }
  }

  const form = h('form.signin', { onsubmit },
    h('h1', {}, title),
    intro ? h('p.hint', {}, intro) : null,
    h('label', {}, 'Server', server),
    h('label', {}, 'Username', name),
    h('label', {}, 'Password', password),
    create ? repeatRow : null,
    codeRow,
    create ? warning : null,
    submit,
    create ? toggle : null,
    message,
    appMenu(here),
  )
  // Once the form is on the page.
  queueMicrotask(() => {
    ;(!server.value ? server : name.value ? password : name).focus()
    checkServer()
  })
  return form
}

/** A small dialog with a form, shown inside `parent`: `fields` go above the message and the button. */
export function formDialog(parent, title, fields, action, run) {
  const dialog = h('dialog.settings')
  const close = () => dialog.remove()
  const message = h('p.message', { role: 'status' })
  const submit = h('button.primary', { type: 'submit' }, action)
  const onsubmit = async (event) => {
    event.preventDefault()
    submit.disabled = true
    try {
      if ((await run(message)) !== false) close()
    } catch (error) {
      message.textContent = error?.message || String(error)
    }
    submit.disabled = false
  }
  dialog.append(
    h('header.bar', {}, h('strong', {}, title), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
    h('form.body.fields', { onsubmit }, fields, message, submit),
  )
  parent.append(dialog)
  dialog.addEventListener('close', close)
  dialog.showModal()
}

/**
 * Asks for the current password and a new one. `link` is the session with
 * the server, `say` tells the user what was done.
 */
export function passwordForm({ link, parent, say }) {
  const current = h('input', { type: 'password', name: 'current', autocomplete: 'current-password', required: true })
  const next = h('input', { type: 'password', name: 'new', autocomplete: 'new-password', required: true })
  const repeat = h('input', { type: 'password', name: 'repeat', autocomplete: 'new-password', required: true })
  formDialog(parent, 'Change password', [
    h('label', {}, 'Current password', current),
    h('label', {}, 'New password', next),
    h('label', {}, 'Repeat new password', repeat),
    h('p.hint', {}, 'Nobody can reset this password for you: if you forget it, your notes, logins, tasks and contacts cannot be recovered.'),
  ], 'Change password', async (message) => {
    const problem = new_password_problem(next.value, repeat.value)
    if (problem) return (message.textContent = problem), false
    message.textContent = 'Making the new keys…'
    try {
      await changePassword(link, current.value, next.value)
    } catch (error) {
      if (error?.status !== 401) throw error
      return (message.textContent = 'The current password is not right.'), false
    }
    say('Your password is changed. Your other devices will ask for the new one.')
  })
  current.focus()
}

/**
 * Turns two-step sign-in off when it is `on`, and on when it is not; either
 * takes a code from the authenticator app. `changed` hears how it ended.
 */
export async function twoStepForm({ link, parent, say, on, changed = () => {} }) {
  const code = codeInput()
  code.required = true
  const wrong = (error, message) => {
    if (!error?.data?.wrong_code) throw error
    message.textContent = 'That code is not right, or was used already. Wait for the next one.'
    code.value = ''
    code.focus()
    return false
  }
  if (on) {
    formDialog(parent, 'Turn off two-step sign-in', [
      h('p.hint', {}, 'Signing in will ask for your password only.'),
      h('label', {}, 'Code from your authenticator app', code),
    ], 'Turn off', async (message) => {
      try {
        await twoStepDisable(link, code.value)
      } catch (error) {
        return wrong(error, message)
      }
      say('Two-step sign-in is off.')
      changed(false)
    })
    code.focus()
    return
  }
  const showSetup = (setup) => {
    const qr = qrcode(0, 'M')
    qr.addData(setup.uri)
    qr.make()
    formDialog(parent, 'Turn on two-step sign-in', [
      h('p.hint', {}, 'Scan this with an authenticator app (on a phone, ', h('a', { href: setup.uri }, 'open it in the app'), '), or type the key in by hand.'),
      h('img.qr', { src: qr.createDataURL(5, 10), alt: 'QR code for the authenticator app', width: '180', height: '180' }),
      h('code.secret', { 'aria-label': 'Key' }, setup.secret.replace(/(.{4})/g, '$1 ').trim()),
      h('label', {}, 'Then enter the code the app shows', code),
      h('p.hint', {}, 'If you lose the app, you cannot sign in on a new device; whoever runs the server can turn this off again (mysync two-step-off).'),
    ], 'Turn on', async (message) => {
      try {
        await twoStepEnable(link, code.value)
      } catch (error) {
        return wrong(error, message)
      }
      say('Two-step sign-in is on.')
      changed(true)
    })
    code.focus()
  }

  const current = h('input', { type: 'password', name: 'current', autocomplete: 'current-password', required: true })
  formDialog(parent, 'Turn on two-step sign-in', [
    h('label', {}, 'Current password', current),
    h('p.hint', {}, 'Confirm your password before adding a new way to sign in.'),
  ], 'Continue', async (message) => {
    message.textContent = 'Checking the password…'
    try {
      const setup = await twoStepSetup(link, current.value)
      current.value = ''
      setTimeout(() => showSetup(setup), 0)
    } catch (error) {
      if (error?.status !== 401) throw error
      message.textContent = 'The current password is not right.'
      current.focus()
      return false
    }
  })
  current.focus()
}
