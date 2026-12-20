import { h } from './dom.js'
import { Files } from './files/files.js'
import { hierarchy } from './files/tree.js'

const pageSize = 100
const order = new Intl.Collator(undefined, { numeric: true })

// The files as an app that attaches them has them: one for a model, so
// that what an upload left on the server is asked about once at a time.
const libraries = new WeakMap()
function libraryOf(model) {
  if (!libraries.has(model)) libraries.set(model, new Files(model))
  return libraries.get(model)
}

/**
 * For an app that attaches files, once when it opens. An upload made from
 * its dialog that stops half way (the server is full, the page is closed)
 * leaves chunks on the server that only this app's own records name: each
 * app keeps a copy of the account of its own. So this app has the server
 * remove them, as the files app does for its uploads: after a sync that
 * left nothing to fetch, and when the server refuses one, as it does when
 * the account is full of them.
 */
export function tidyAttachments(model) {
  const library = libraryOf(model)
  model.addEventListener('synced', event => { if (!event.detail?.more) library.removeDeleted() })
  model.addEventListener('refused', () => library.reclaimAfterRefusal())
}

// Store links on the file so an edit to a task, contact or note cannot erase them.
export function attachments(model, getId) {
  return h('button', { type: 'button', onclick: () => {
    const id = getId()
    if (!id) return
    const library = libraryOf(model)
    const dialog = h('dialog.settings.attachments', { 'aria-label': 'Attachments' })
    const results = h('div.results')
    const message = h('p.hint', { role: 'status' })
    let attached, available, limit = pageSize
    const search = h('input', { type: 'search', placeholder: 'Name or path', 'aria-label': 'Find a file by name or path',
      oninput: () => {
        limit = pageSize
        render()
        results.scrollTop = 0
      },
    })
    const uploadButton = h('button.primary', { type: 'button', onclick: () => upload.click() }, 'Upload')
    const upload = h('input', { type: 'file', hidden: true, 'aria-label': 'Upload attachment', onchange: async () => {
      const file = upload.files[0]
      if (!file) return
      uploadButton.disabled = true
      try {
        message.textContent = 'Uploading…'
        await library.upload(file, '', null, () => {}, [id])
        message.textContent = 'Attached'
        results.scrollTop = 0
      } catch (e) { message.textContent = e.message }
      finally { uploadButton.disabled = false; upload.value = '' }
    } })

    // Rebuild paths only when the library changes, not on every keystroke.
    function refresh() {
      const tree = hierarchy(library.list())
      attached = []
      available = []
      for (const file of tree.byId.values()) {
        if (file.folder || file.trashed) continue
        const folders = tree.path(tree.parents.get(file.id)).map(f => f.name)
        const path = [...folders, file.name].join('/')
        const group = file.links?.includes(id) ? attached : available
        group.push({ file, folder: folders.join(' / ') || 'Root', path, key: path.toLowerCase() })
      }
      const compare = (a, b) => order.compare(a.file.name, b.file.name) || order.compare(a.path, b.path)
      attached.sort(compare)
      available.sort(compare)
      render()
    }

    function row({ file, folder, path }, linked) {
      const label = 'attachment-' + file.id
      return h('li', {},
        h('a', { id: label, title: path, href: '../files/#' + file.id, target: '_blank', rel: 'noopener' },
          h('span', {}, file.name), h('small', {}, folder)),
        h('button', { type: 'button', 'aria-describedby': label, onclick: () => {
          try {
            message.textContent = ''
            const links = linked ? file.links.filter(x => x !== id) : [...(file.links || []), id]
            library.save(file, { links })
          } catch (e) { message.textContent = e.message }
        } }, linked ? 'Detach' : 'Attach'))
    }

    function render() {
      const query = search.value.trim().toLowerCase().replace(/\s*\/\s*/g, '/')
      const matches = query ? available.filter(item => item.key.includes(query)) : available
      results.replaceChildren()
      if (attached.length) results.append(
        h('h3', {}, 'Attached', h('span', {}, attached.length)),
        h('ul.attached', {}, attached.map(item => row(item, true))))
      results.append(h('h3', {}, query ? 'Search results' : 'Files', h('span', {}, matches.length.toLocaleString())))
      if (!matches.length) {
        results.append(h('p.hint', {}, query ? 'No matching files available to attach.' :
          attached.length ? 'All files are attached.' : 'No files yet. Upload a file to attach it.'))
        return
      }
      const list = h('ul', {}, matches.slice(0, limit).map(item => row(item, false)))
      results.append(list)
      if (matches.length <= limit) return
      const more = h('button.more', { type: 'button', onclick: () => {
        const next = matches.slice(limit, limit + pageSize).map(item => row(item, false))
        list.append(...next)
        limit += pageSize
        if (limit >= matches.length) more.remove()
        next[0].querySelector('a').focus({ preventScroll: true })
      } }, 'Show more')
      results.append(more)
    }

    dialog.oncancel = event => { if (uploadButton.disabled) event.preventDefault() }
    dialog.append(h('header.bar', {}, h('strong', {}, 'Attachments'), h('span.spacer'),
      h('button', { type: 'button', onclick: () => { if (!uploadButton.disabled) dialog.close() } }, 'Close')),
      h('div.tools', {}, search, uploadButton, upload), message, results)
    document.body.append(dialog)
    for (const event of ['change','synced']) model.addEventListener(event, refresh)
    dialog.onclose = () => {
      for (const event of ['change','synced']) model.removeEventListener(event, refresh)
      dialog.remove()
    }
    refresh()
    dialog.showModal()
  } }, 'Attachments')
}
