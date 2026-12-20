import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { h } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { saveSession, setUnsent } from '../storage.js'
import { claimTab, releaseTab } from '../tab.js'
import { updateNotice } from '../update.js'
import { hierarchy } from './tree.js'
import { previewPane } from './preview.js'
import { Files, bufferLimit } from './files.js'
import { Synced } from '../sync.js'

function size(n) {
  if (n < 1024) return n + ' B'
  if (n < 1024 ** 2) return Math.ceil(n / 1024) + ' KiB'
  if (n < 1024 ** 3) return (n / 1024 ** 2).toFixed(1) + ' MiB'
  return (n / 1024 ** 3).toFixed(2) + ' GiB'
}
const app = 'myfiles'
// Capture entries during the drop event, before the browser clears the transfer.
async function droppedItems(transfer) {
  const items = [...transfer.items].filter(i => i.kind === 'file')
  if (!items.length || !items[0].webkitGetAsEntry)
    return Array.from(transfer.files, file => ({ file, path: file.name }))
  const entries = items.map(i => i.webkitGetAsEntry())
  const result = []
  async function visit(entry, prefix) {
    if (!entry) throw Error('Cannot read this drop. Use Upload or Upload folder.')
    const path = prefix + entry.name
    if (entry.isFile) {
      const file = await new Promise((resolve, reject) => entry.file(resolve, reject))
      result.push({ path, file })
      return
    }
    result.push({ path })
    const reader = entry.createReader()
    // A directory may arrive in multiple batches.
    while (true) {
      const batch = await new Promise((resolve, reject) => reader.readEntries(resolve, reject))
      if (!batch.length) break
      for (const child of batch) await visit(child, path + '/')
    }
  }
  for (const entry of entries) await visit(entry, '')
  return result
}

function treeIcon(shape) {
  const ns = 'http://www.w3.org/2000/svg'
  const svg = document.createElementNS(ns, 'svg')
  svg.setAttribute('viewBox', '0 0 20 20')
  svg.setAttribute('aria-hidden', 'true')
  const path = document.createElementNS(ns, 'path')
  path.setAttribute('d', shape)
  svg.append(path)
  return svg
}

function login(last, notice) {
  show(signInForm({ here: 'files', title: app, intro: 'Your encrypted files and documents.', last, notice,
    async enter(...args) {
      const session = await signIn(...args)
      saveSession(session)
      await openFiles(session)
    },
  }))
}

async function openFiles(session) {
  const { records, model } = await openStored(Synced, session, app, 'files')
  const library = new Files(model)
  let parent = '', selectedId = '', busy = false, flat = false
  let items, tree, refreshTimer, stale = true
  function refreshTree() {
    if (!stale) return
    items = library.list()
    tree = hierarchy(items)
    stale = false
  }
  function changed(event) {
    stale = true
    pending()
    // Batch folder creation and uploads without rebuilding the list per file.
    if (!busy || event.type === 'synced') return render()
    refreshTimer ??= setTimeout(() => {
      refreshTimer = undefined
      if (stale && !model.stopped) render()
    }, 500)
  }
  const expanded = new Set()
  let scope = ''
  const localOnly = h('input', { type: 'checkbox', onchange: () => {
    scope = localOnly.checked ? parent : ''
    render()
    search.focus()
  } })
  const scopeLabel = h('span')
  const scopeRow = h('label.scope', {}, localOnly, scopeLabel)
  const message = h('div.toast.hidden', { role: 'status' })
  const list = h('ul.notes.file-tree', { 'aria-label': 'Folders and files' })
  const search = h('input', { type: 'search', placeholder: 'Search files and folders', 'aria-label': 'Search files', oninput: render })
  const filter = h('select', { 'aria-label': 'View', onchange: () => {
    scope = selectedId = parent = search.value = ''
    render()
  } }, ['All files','Favorites','Recycle bin'].map(v => h('option', {}, v)))
  const controls = h('header.bar')
  const heading = h('div.heading')
  const content = h('section.preview')
  const preview = previewPane(library, content)
  const trail = h('div.trail', { 'aria-label': 'Upload location' })
  let timer
  function say(text) {
    clearTimeout(timer)
    message.textContent = text
    message.classList.toggle('hidden', !text)
    timer = setTimeout(() => message.classList.add('hidden'), 6000)
  }
  const run = fn => async event => {
    try { await fn(event) } catch (e) {
      const target = document.querySelector('dialog[open] .problem')
      if (target) target.textContent = e.message || String(e)
      else say(e.message || String(e))
    }
  }
  const button = (label, fn, cls = '') => h('button' + cls, { type: 'button', onclick: run(fn) }, label)
  function modal(title, ...children) {
    const d = h('dialog.settings.file', {}, h('header.bar', {}, h('strong', {}, title), h('span.spacer'), button('Close', () => d.close())),
      h('div.body', {}, h('div.problem', { role: 'alert' }), ...children))
    shell.append(d)
    d.onclose = () => d.remove()
    d.showModal()
    return d
  }
  function reveal(id) {
    scope = ''
    refreshTree()
    const item = tree.byId.get(id)
    filter.value = item?.trashed ? 'Recycle bin' : 'All files'
    search.value = ''
    parent = item?.folder ? id : tree.parents.get(id) || ''
    selectedId = item && (!item.folder || item.trashed) ? id : ''
    for (const f of tree.path(parent)) expanded.add(f.id)
    render(id)
    list.querySelector('.selected')?.scrollIntoView({ block: 'nearest' })
  }
  function edit(item, destination = parent) {
    const name = h('input', { value: item?.name || '', required: true, autocomplete: 'off' })
    const folder = h('select', {}, h('option', { value: '' }, 'Root'))
    for (const {item: f} of tree.visible(new Set(tree.byId.keys()))) {
      if (!f.folder) continue
      const chain = tree.path(f.id)
      if (item && chain.some(x => x.id === item.id)) continue
      folder.append(h('option', { value: f.id }, chain.map(x => x.name).join(' / ')))
    }
    folder.value = item?.parent ?? destination
    const field = (label, input) => h('label', {}, label, input)
    const d = modal(item ? 'Details' : 'New folder', h('form', { onsubmit: run(event => {
      event.preventDefault()
      const id = library.save(item, { name: name.value.trim(), parent: folder.value, folder: item?.folder ?? true })
      d.close()
      reveal(id)
    }) }, field('Name', name), field('Location', folder),
    h('button.primary', { type: 'submit' }, 'Save')))
    name.focus()
  }
  // New versions of files that the server has yet to take: id → name. Until
  // it has one, the file may turn out to be deleted for good on another
  // device, and then the new version goes with it (the core's rule: such a
  // file would otherwise be back with its data gone). That is said, and to
  // stay: whoever uploaded it may be about to throw their own copy away.
  const replacing = new Map()
  function settle({ detail }) {
    if (!replacing.size) return
    const items = new Map(library.list().map(item => [item.id, item]))
    for (const [id, name] of replacing) {
      if (items.get(id)?.dirty) continue
      replacing.delete(id)
      if (!items.has(id) && detail?.changed?.includes(id)) {
        modal('New version not saved', h('p', {}, '“' + name + '” was deleted for good on another device ' +
          'before its new version reached the server. The new version was not saved. ' +
          'To keep it, upload it again as a new file.'))
      }
    }
  }
  async function upload(entries, previous, destination = parent) {
    if (busy) throw Error('Wait for the current upload to finish.')
    busy = true
    let done = 0, current = ''
    try {
      const folders = new Map()
      const total = entries.filter(e => e.file).length
      let last
      for (const { path, file } of entries) {
        current = path
        const parts = path.split('/')
        if (file) parts.pop()
        let location = destination, key = ''
        for (const name of parts) {
          key += name + '/'
          if (!folders.has(key)) folders.set(key, library.save(null, { name, parent: location, folder: true }))
          location = folders.get(key)
        }
        if (!file) continue
        const label = (total > 1 ? (done + 1) + '/' + total + ' · ' : '') + file.name
        say('Encrypting ' + label + '…')
        last = await library.upload(file, location, previous, n => say(label + ' · ' + size(n) + ' of ' + size(file.size)))
        if (previous) replacing.set(last, previous.name)
        done++
      }
      if (!entries.length) return say('No files selected.')
      reveal(folders.size ? folders.values().next().value : last)
      await model.writes
      // A sync already under way began before this save and cannot carry it.
      while (model.syncing) await new Promise(resolve => model.addEventListener('status', resolve, { once: true }))
      await model.syncNow()
      // Complete is what the server took, and of a new version only what
      // is still there after it answered: see `settle`.
      const saved = !previous || replacing.has(last) || library.list().some(item => item.id === last)
      say(!saved ? 'The new version was not saved.'
        : model.unsent ? 'Waiting for metadata sync. Keep this tab open.' : 'Upload complete.')
    } catch (error) {
      throw Error('Upload stopped after ' + done + ' files. ' + current + ' · ' + error.message)
    } finally { busy = false }
  }
  function pick(previous, destination = parent, directory = false) {
    const input = h('input', { type: 'file', multiple: !previous, webkitdirectory: directory, onchange: run(() => {
      const entries = Array.from(input.files, file => ({ file, path: directory ? file.webkitRelativePath : file.name }))
      if (directory && entries.some(e => !e.path.includes('/'))) throw Error('Folder paths unavailable in this browser.')
      return upload(entries, previous, destination)
    }) })
    if (directory && !('webkitdirectory' in input)) throw Error('Folder selection is unavailable in this browser.')
    input.click()
  }
  async function read(item) {
    if (item.data.size > bufferLimit && window.showSaveFilePicker) {
      if (busy) throw Error('Wait for the current transfer to finish.')
      busy = true
      const controller = new AbortController()
      const cancel = button('Cancel', () => controller.abort(), '.link')
      try {
        let handle
        try {
          handle = await window.showSaveFilePicker({ suggestedName: item.name })
        } catch (error) {
          if (error.name === 'AbortError') return
          throw error
        }
        await library.downloadTo(item.data, await handle.createWritable(), n => {
          say('Downloading ' + item.name + ' · ' + size(n) + ' of ' + size(item.data.size))
          message.append(' ', cancel)
        }, controller.signal)
        return say('Download complete.')
      } catch (error) {
        if (controller.signal.aborted) return say('Download cancelled.')
        throw error
      } finally { busy = false }
    }
    if (item.data.size > 128 * 1024 ** 2)
      throw Error('For downloads over 128 MiB, use Chrome or Edge on desktop over HTTPS, or the iOS app.')
    const url = URL.createObjectURL(await library.read(item.data))
    h('a', { download: item.name, href: url }).click()
    setTimeout(() => URL.revokeObjectURL(url), 60000)
  }
  // The server returns accepted revisions newest first. Use that order even
  // if the server clock was adjusted between two saves.
  function dates(versions) {
    const stamp = at => h('time', { datetime: new Date(at).toISOString() }, new Date(at).toLocaleString())
    return h('div.dates', {}, h('span', {}, 'Created ', stamp(versions.at(-1).at)),
      h('span', {}, 'Modified ', stamp(versions[0].at)))
  }
  function metadata(item) {
    const node = h('div.hint', {}, item.dirty ? 'Waiting for sync' : 'Loading dates…')
    const refresh = () => {
      if (model.stopped || !node.isConnected) return
      library.history(item.id).then(versions => {
        if (versions.length) node.replaceChildren(dates(versions))
        else node.textContent = 'No synced versions yet.'
      }).catch(() => { node.textContent = 'History unavailable.' })
    }
    if (item.dirty) {
      const synced = () => {
        if (node.isConnected && library.list().find(x => x.id === item.id)?.dirty) return
        model.removeEventListener('synced', synced)
        refresh()
      }
      model.addEventListener('synced', synced)
      queueMicrotask(() => node.closest('dialog')?.addEventListener('close', () =>
        model.removeEventListener('synced', synced), { once: true }))
    } else queueMicrotask(refresh)
    return node
  }
  async function history(item) {
    const versions = await library.history(item.id)
    if (!versions.length) return say('No synced versions yet.')
    const d = modal('Version history', dates(versions),
      item.folder && h('p.hint', {}, 'Restore the folder name, location and favorite status. Contents keep their own history.'),
      ...versions.map(({ fields, at, rev }) => {
        const location = !fields.parent ? 'Root' : tree.byId.has(fields.parent)
          ? tree.path(fields.parent).map(f => f.name).join(' / ') : 'Missing folder'
        return h('article', {}, h('div', {}, fields.name,
          h('small', {}, [location, fields.favorite && 'Favorite', fields.trashed && 'In bin'].filter(Boolean).join(' · ')),
          h('small', {}, new Date(at).toLocaleString() + ' · #' + rev)),
        !item.folder && button('Download', () => read(fields)),
        button('Restore', async () => {
          if (item.folder) {
            if (tree.byId.get(item.id)?.dirty) throw Error('Sync this folder before restoring it.')
            if (fields.parent && (!tree.byId.has(fields.parent) || tree.byId.get(fields.parent).trashed))
              throw Error('Restore the original parent folder first.')
            library.save(item, { name: fields.name, parent: fields.parent, favorite: fields.favorite })
            reveal(item.id)
          } else {
            // Chunks are authenticated on every later read; no full download here.
            library.save(item, { data: fields.data })
          }
          d.close()
        }))
      }))
  }
  function actions(item) {
    const action = (label, fn) => button(label, async () => { d.close(); await fn() })
    const d = modal(item.name, metadata(item), h('div.actions', {},
      item.folder && action('Search in this folder', () => {
        reveal(item.id)
        scope = item.id
        render()
        search.focus()
      }),
      item.folder && action('New subfolder', () => edit(null, item.id)),
      item.folder && action('Upload here', () => pick(null, item.id)),
      item.folder && action('Upload folder here', () => pick(null, item.id, true)),
      action('Rename or move', () => edit(item)),
      action(item.favorite ? 'Remove favorite' : 'Add favorite', () => library.save(item, { favorite: !item.favorite })),
      !item.folder && action('Upload new version', () => pick(item)),
      action('Version history', () => history(item)),
      !item.folder && action('Keep offline', async () => { await library.stream(item.data, { pin: true }); say('This version is saved in this browser.') }),
      !item.folder && action('Remove offline copy', async () => { await library.removeOffline(item.data); say('Local copy removed.') }),
      action('Copy link', async () => { await navigator.clipboard.writeText(new URL('./#' + item.id, location.href).href); say('Link copied. Sign-in required.') }),
      action('Move to bin', () => {
        if (item.folder && tree.children.has(item.id) &&
          !confirm('Move this folder and all its contents to the bin? Any attachments inside will be hidden.')) return
        if (item.links?.length && !confirm('This file is attached to other items. Move it to the bin and hide those attachments?')) return
        library.save(item, { trashed: Date.now() })
      })))
  }
  function restore(item) {
    library.save(item, { trashed: undefined, parent: tree.parents.get(item.id) })
    reveal(item.id)
  }

  function deleteBinned(item) {
    const contents = item.folder ? ' and the contents moved to the bin with it' : ''
    if (confirm('Permanently delete “' + item.name + '”' + contents + '? This cannot be undone.'))
      library.deleteBinned(item)
  }

  function row({ item, depth }) {
    const bin = filter.value === 'Recycle bin'
    const fullPath = tree.path(item.id).map(f => f.name).join(' / ')
    const count = tree.children.get(item.id)?.length ?? 0
    const meta = [flat && tree.path(item.parent).map(f => f.name).join(' / '),
      item.folder ? bin ? 'Folder' : count + (count === 1 ? ' item' : ' items') : size(item.data.size),
      item.links?.length && 'Attached',
      item.conflict && 'Conflict copy', item.dirty && 'Pending'].filter(Boolean)
    const isFolder = item.folder && !bin
    const open = expanded.has(item.id)
    const selected = item.id === (selectedId || parent)
    const name = h('button.entry', {
      type: 'button', title: fullPath, 'aria-label': item.name,
      'aria-expanded': isFolder && !flat ? String(open) : null,
      'aria-current': selected && 'true',
      onclick: () => {
        if (isFolder && flat) return reveal(item.id)
        if (isFolder) {
          scope = ''
          if (open && parent === item.id && !selectedId) {
            expanded.delete(item.id)
            parent = tree.parents.get(item.id)
          } else {
            expanded.add(item.id)
            parent = item.id
          }
          selectedId = ''
        } else selectedId = item.id
        say('')
        render()
        if (isFolder) list.querySelector('[data-id="' + item.id + '"] .entry')?.focus({ preventScroll: true })
      },
    }, h('span.title', {}, item.favorite && '★ ', item.name),
    meta.length > 0 && h('span.meta', {}, meta.join(' · ')))
    const toggle = h('button.disclosure', {
      type: 'button', 'aria-label': (open ? 'Collapse ' : 'Expand ') + item.name,
      'aria-expanded': String(open), onclick: () => {
        if (open) {
          expanded.delete(item.id)
          if (tree.path(selectedId || parent).some(f => f.id === item.id)) {
            scope = ''
            selectedId = ''
            parent = tree.parents.get(item.id)
          }
        } else expanded.add(item.id)
        render()
        list.querySelector('[data-id="' + item.id + '"] .disclosure')?.focus({ preventScroll: true })
      },
    }, treeIcon('M7.5 5 L12.5 10 L7.5 15'))
    const options = h('button.more', { type: 'button', 'aria-label': 'Options for ' + item.name,
      onclick: () => actions(item) }, '···')
    return h('li', { class: selected ? 'selected' : '', 'data-id': item.id,
      style: 'margin-left:' + Math.min(depth * 1.05, 7) + 'rem' },
      isFolder && !flat ? toggle : h('span.file-icon', {}, treeIcon(item.folder
        ? 'M2 5 Q2 4 3 4 H8 L10 6 H17 Q18 6 18 7 V15 Q18 16 17 16 H3 Q2 16 2 15 Z'
        : 'M4 3 Q4 2 5 2 H11 L16 7 V17 Q16 18 15 18 H5 Q4 18 4 17 Z M11 2 V7 H16 M7 11 H13 M7 14 H11')),
      name, isFolder && options)
  }

  let page = 0, lastView
  const pageSize = 200
  function render(focusId) {
    refreshTree()
    const link = location.hash.slice(1)
    if (link && tree.byId.has(link)) {
      window.history.replaceState(null, '', location.pathname)
      return reveal(link)
    }
    const query = search.value.trim().toLowerCase()
    const view = filter.value
    const bin = view === 'Recycle bin'
    flat = !!query || view !== 'All files'
    if (!tree.byId.has(parent) || tree.byId.get(parent)?.trashed) parent = ''
    if (!tree.byId.has(scope) || tree.byId.get(scope)?.trashed) scope = ''
    let rows
    if (flat) {
      rows = items.filter(x => !!x.trashed === bin &&
        (view !== 'Favorites' || x.favorite) &&
        (!scope || !query || tree.path(tree.parents.get(x.id)).some(f => f.id === scope)) &&
        (!query || x.name.toLowerCase().includes(query)))
        .sort(tree.order)
        .map(item => ({ item, depth: 0 }))
    } else {
      for (const folder of tree.path(selectedId || parent)) if (folder.folder) expanded.add(folder.id)
      rows = tree.visible(expanded)
    }
    if (!rows.some(r => r.item.id === selectedId)) selectedId = ''
    const selected = tree.byId.get(selectedId)
    if (selected && !bin && !query) parent = tree.parents.get(selectedId)
    const target = tree.byId.get(scope || parent)
    scopeRow.hidden = !target || bin
    localOnly.checked = !!scope
    scopeLabel.textContent = target ? 'Only in “' + target.name + '” and subfolders' : ''
    const locationPath = tree.path(parent)
    if (bin) {
      const empty = button('Empty bin', () => {
        if (confirm('Permanently delete all files and folders in the recycle bin, including hidden search results? This cannot be undone.'))
          library.emptyBin()
      }, '.danger')
      empty.disabled = !items.some(item => item.trashed)
      trail.replaceChildren(empty)
    } else trail.replaceChildren(button('Root', () => reveal(''), '.link'),
      ...locationPath.flatMap(f => [' / ', button(f.name, () => reveal(f.id), '.link')]))
    const key = JSON.stringify([query, view, scope])
    const scroll = key === lastView ? list.scrollTop : 0
    if (key !== lastView) page = 0
    lastView = key
    if (typeof focusId === 'string') page = Math.max(0, Math.floor(rows.findIndex(r => r.item.id === focusId) / pageSize))
    page = Math.min(page, Math.max(0, Math.ceil(rows.length / pageSize) - 1))
    const start = page * pageSize
    function turn(delta) {
      page += delta
      render()
      list.scrollTop = 0
    }
    list.replaceChildren(...rows.slice(start, start + pageSize).map(row))
    if (page) list.prepend(h('li', {}, button('Previous ' + pageSize, () => turn(-1))))
    if (start + pageSize < rows.length)
      list.append(h('li', {}, button('Next ' + Math.min(pageSize, rows.length - start - pageSize), () => turn(1))))
    if (!rows.length) list.append(h('li.none', {}, model.fetching ? 'Syncing files…' : query ?
      'No matches.' : view === 'All files' ? 'Drop files here or choose Upload.' : 'Nothing here yet.'))
    list.scrollTop = scroll
    shell.dataset.open = selected ? 'note' : 'list'
    if (!selected) {
      preview.clear()
      return
    }
    controls.replaceChildren(
      button('‹ Files', () => { selectedId = ''; render() }, '.back'),
      h('span.spacer'),
      ...(!selected.folder ? [button('Download', () => read(selected))] : []),
      ...(bin ? [button('Restore', () => restore(selected)), button('Delete permanently', () => deleteBinned(selected), '.danger')]
        : [button('Details', () => actions(selected))]))
    heading.replaceChildren(h('h2', {}, selected.name),
      h('p.hint', {}, [tree.path(selected.parent).map(f => f.name).join(' / ') || 'Root',
        !selected.folder && size(selected.data.size)].filter(Boolean).join(' · ')))
    preview.display(selected.folder ? null : selected)
  }
  const shell = h('div.shell', { ondragover: e => e.preventDefault(), ondrop: run(async e => {
    e.preventDefault()
    const destination = parent
    if (e.dataTransfer.files.length) return upload(await droppedItems(e.dataTransfer), null, destination)
  }) },
  h('aside.sidebar', {},
    updateNotice(app, () => model.writes),
    h('header.bar.uploads', {}, button('New folder', () => edit(), '.grow'),
      button('Upload folder', () => pick(null, parent, true), '.grow'), button('Upload', () => pick(), '.primary.grow')),
    h('div.searchbox', {}, search, scopeRow, filter, trail),
    list, appMenu('files'),
    h('footer.bar', {}, statusButton(model), h('span.spacer'), button('Settings', () =>
      modal('Settings', ...accountSetting(), h('hr'), h('p.hint', {}, 'Signed in as ',
        h('strong', {}, session.username), ' on ', new URL(session.server).host)), '.link'))),
  h('main.pane.files', {}, controls, heading, content),
  h('div.empty', {}, h('p', {}, 'No file selected.'), button('Upload a file', () => pick(), '.primary')),
  message)
  const close = async () => {
    clearTimeout(refreshTimer)
    preview.clear()
    model.stop()
    releaseTab()
    await model.writes
    records.close()
  }
  const pending = () => setUnsent(app, model.unsent)
  model.addEventListener('change', changed)
  model.addEventListener('status', pending)
  model.addEventListener('synced', changed)
  model.addEventListener('synced', settle)
  // What deleted files had and what uploads that stopped left is removed
  // from the server: see `tidy`.
  library.tidy()
  model.addEventListener('fetching', render)
  model.addEventListener('signedout', async () => { await close(); leaveSignedOut(app, session) })
  window.addEventListener('beforeunload', event => { if (busy) event.preventDefault() })
  window.addEventListener('hashchange', render)
  claimTab(session, async () => { await close(); showTakenOver(app) }, app)
  show(shell)
  render()
  model.start()
}

startApp({ app, open: openFiles, signIn: login })
