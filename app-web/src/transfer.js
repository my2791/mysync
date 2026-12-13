import { read_app_file } from './core/mysync_core.js'
import { h } from './dom.js'

// The browser handles file selection and confirmation. Only encrypted bytes
// and the import summary cross the boundary for the vault and repositories.
export function transferSettings(app, model, shell, closeSettings, say) {
  const encrypted = app !== 'tasks'
  const explanation = {
    vault: 'Includes passkeys, passwords, one-time code secrets, cards, identities, secure notes and SSH keys. Anyone with the file and its password can use these credentials.',
    repos: 'Includes provider accounts and access tokens. Git repositories stay with their providers.',
    tasks: 'Choose a mytasks JSON export. Existing tasks and lists stay unchanged.',
  }[app]
  const picker = h('input.hidden', { type: 'file', accept: encrypted ? '.mysync' : '.json,application/json',
    'aria-label': app + ' import file', onchange: () => {
      const [file] = picker.files
      if (file) open(file)
    } })

  function open(file) {
    closeSettings()
    const dialog = h('dialog.settings')
    const body = h('div.body')
    const password = h('input', { type: 'password', placeholder: 'File password', 'aria-label': 'File password', autocomplete: 'off' })
    const repeat = h('input', { type: 'password', placeholder: 'Repeat file password', 'aria-label': 'Repeat file password', autocomplete: 'new-password' })
    const message = h('p.message')
    let parsed
    function close() {
      password.value = repeat.value = ''
      parsed?.free()
      parsed = null
      dialog.remove()
    }
    const run = h('button.primary', { type: 'button', onclick: processFile }, file ? 'Preview import' : 'Save encrypted file')
    dialog.append(h('header.bar', {}, h('strong', {}, file ? 'Import' : 'Encrypted export'), h('span.spacer'),
      h('button', { type: 'button', onclick: close }, 'Close')), body)
    body.append(h('p.hint', {}, explanation))
    if (encrypted) {
      if (!file) body.append(h('p.hint', {}, 'Choose a strong, separate file password. It cannot be recovered. Only active entries are included.'))
      body.append(password)
      if (!file) body.append(repeat)
    }
    body.append(message, run)
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    if (encrypted) password.focus()
    else processFile()

    async function processFile() {
      run.disabled = true
      try {
        if (!file) {
          const bytes = model.replica.export_protected(app, password.value, repeat.value)
          const url = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }))
          h('a', { href: url, download: 'mysync-' + app + '-' + new Date().toISOString().slice(0, 10) + '.mysync' }).click()
          setTimeout(() => URL.revokeObjectURL(url), 60000)
          close()
          return
        }
        const bytes = new Uint8Array(await file.arrayBuffer())
        if (!dialog.open) return
        parsed = read_app_file(app, bytes, password.value, Date.now())
        password.value = ''
        const preview = JSON.parse(model.replica.app_file_summary(parsed))
        body.replaceChildren(h('p', {}, preview.headline), ...preview.facts.map(text => h('p.hint', {}, text)), message,
          h('button.primary', { type: 'button', disabled: !preview.fresh, onclick: () => {
            try {
              const count = model.replica.import_app_file(parsed)
              if (count) model.changed()
              close()
              say('Imported ' + count + (count === 1 ? ' item.' : ' items.'))
            } catch (error) { message.textContent = error.message }
          } }, preview.action))
        message.textContent = ''
      } catch (error) {
        message.textContent = error.message
        run.disabled = false
      }
    }
  }
  return [picker, h('div.option', {}, h('span', {}, h('strong', {}, encrypted ? 'Encrypted ' + app + ' file' : 'Import tasks'),
    h('span.hint', {}, explanation))),
    h('button', { type: 'button', onclick: () => picker.click() }, encrypted ? 'Import encrypted file…' : 'Import JSON…'),
    encrypted && h('button', { type: 'button', onclick: () => open(null) }, 'Export encrypted file…'), h('hr')]
}
