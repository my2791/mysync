import { h } from './dom.js'
import { Files } from './files/files.js'

// Store links on the file so an edit to a task, contact or note cannot erase them.
export function attachments(model, getId) {
  return h('button', { type: 'button', onclick: () => {
    const id = getId()
    if (!id) return
    const library = new Files(model)
    const dialog = h('dialog.settings')
    const body = h('div.body')
    const message = h('span.hint', { role: 'status' })
    const search = h('input', { type: 'search', placeholder: 'Find a file', 'aria-label': 'Find a file', oninput: render })
    const upload = h('input', { type: 'file', 'aria-label': 'Upload attachment', onchange: async () => {
      const file = upload.files[0]
      if (!file) return
      upload.disabled = true
      try {
        message.textContent = 'Uploading…'
        await library.upload(file, '', null, () => {}, [id])
        message.textContent = 'Attached'
      } catch (e) { message.textContent = e.message }
      finally { upload.disabled = false; upload.value = '' }
    } })
    function render() {
      const files = library.list().filter(f => !f.folder && !f.trashed)
      const linked = f => f.links?.includes(id)
      body.replaceChildren(...files.filter(f => linked(f) || f.name.toLowerCase().includes(search.value.toLowerCase()))
        .sort((a,b) => Number(!!linked(b)) - Number(!!linked(a))).map(f =>
          h('div.option', {}, h('a.button', { href: '../files/#' + f.id, target: '_blank', rel: 'noopener' }, f.name),
            h('button', { type: 'button', onclick: () => {
              try {
                const links = linked(f) ? f.links.filter(x => x !== id) : [...(f.links || []), id]
                library.save(f, { links })
              } catch (e) { message.textContent = e.message }
            } }, linked(f) ? 'Detach' : 'Attach'))))
    }
    dialog.oncancel = event => { if (upload.disabled) event.preventDefault() }
    dialog.append(h('header.bar', {}, h('strong', {}, 'Attachments'), h('span.spacer'),
      h('button', { type: 'button', onclick: () => { if (!upload.disabled) dialog.close() } }, 'Close')),
      h('div.body', {}, upload, message, search), body)
    document.body.append(dialog)
    for (const event of ['change','synced']) model.addEventListener(event, render)
    dialog.onclose = () => {
      for (const event of ['change','synced']) model.removeEventListener(event, render)
      dialog.remove()
    }
    render()
    dialog.showModal()
  } }, 'Attachments')
}
