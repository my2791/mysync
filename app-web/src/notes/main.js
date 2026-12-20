import { attachments } from '../attachments.js'
import { read_backup } from '../core/mysync_core.js'
import { createAccount, signIn } from '../account.js'
import { formDialog as dialogIn, signInForm } from '../account-forms.js'
import { core } from '../api.js'
import { h } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { createEditor } from './editor.js'
import { noteImages } from './images.js'
import { Notes, cleanTag, describeQuery } from './notes.js'
import { createSearchBuilder } from './search.js'
import { saveSession, setUnsent } from '../storage.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { updateNotice } from '../update.js'
import { claimTab, releaseTab } from '../tab.js'

function showSignIn(last, notice = '') {
  show(signInForm({
    here: 'notes',
    title: 'mynotes',
    last,
    notice,
    create: 'Your password encrypts your notes on this device before they are sent. Nobody can reset it for you: if you forget it, your notes cannot be recovered.',
    async enter(server, username, password, code, creating) {
      const session = await (creating ? createAccount(server, username, password) : signIn(server, username, password, code))
      saveSession(session)
      await openNotes(session)
    },
  }))
}

async function openNotes(session) {
  const { records, model: notes } = await openStored(Notes, session, 'mysync', 'notes')

  let openId = null
  // The sidebar shows all notes, the notes with a tag, or those of a saved view;
  // while a search is being put together, it shows what that search finds.
  let tagFilter = null
  let viewId = null
  let searching = false
  let editingView = null
  let saveTimer = null

  const status = statusButton(notes)
  const list = h('ul.notes')
  const selectBar = h('div.selectbar')
  const tagBar = h('ul.tagbar')
  const backlinks = h('div.backlinks.hidden')
  const builder = createSearchBuilder({ tags: () => notes.tags().map(({ tag }) => tag), onChange: () => { renderList(); renderSearch() } })
  const viewName = h('input', { type: 'text', placeholder: 'Name of the view', 'aria-label': 'Name of the view', autocomplete: 'off', maxlength: '60', oninput: () => renderSearch(), onkeydown: (event) => { if (event.key === 'Enter') saveView() } })
  const saveViewButton = h('button.primary', { type: 'button', onclick: () => saveView() }, 'Save as view')
  const deleteViewButton = h('button.danger', { type: 'button', onclick: () => deleteView() }, 'Delete view')
  const searchTitle = h('strong')
  const searchBox = h('section.searchbox.hidden', { 'aria-label': 'Search' },
    h('div.searchbox-head', {}, searchTitle, h('span.spacer'), h('button.q-remove', { type: 'button', 'aria-label': 'Close the search', title: 'Close the search', onclick: () => closeSearch() }, '×')),
    builder.element,
    h('div.searchbox-save', {}, viewName, saveViewButton),
    deleteViewButton,
  )
  const banner = h('div.banner.hidden')
  const updateBar = updateNotice('mysync', async () => { save(); await notes.writes })
  const toast = h('div.toast.hidden', { role: 'status' })
  const editorHost = h('div.editor')
  // What is typed and not yet saved counts as unsent too, so that signing
  // out elsewhere on the site warns about it.
  const tellUnsent = (typing = false) => setUnsent('mysync', notes.unsent + (typing ? 1 : 0))
  const scheduleSave = () => {
    clearTimeout(saveTimer)
    saveTimer = setTimeout(save, 400)
    tellUnsent(true)
  }
  const titleInput = h('input.title-input', {
    type: 'text', placeholder: 'Title', 'aria-label': 'Title', autocomplete: 'off', maxlength: '200',
    oninput: scheduleSave,
    onchange: () => save(),
    onkeydown: (event) => { if (event.key === 'Enter') { event.preventDefault(); editor.focus() } },
  })
  const tagMenu = h('ul.tag-menu.hidden', { role: 'listbox', id: 'tag-menu', 'aria-label': 'Tags' })
  let menuItems = []
  let menuIndex = -1
  const tagInput = h('input.tag-input', {
    type: 'text', placeholder: 'Add a tag', 'aria-label': 'Add a tag', role: 'combobox', 'aria-controls': 'tag-menu', 'aria-autocomplete': 'list',
    autocapitalize: 'none', autocomplete: 'off', autocorrect: 'off', spellcheck: 'false',
    oninput: () => renderTagMenu(),
    onfocus: () => renderTagMenu(),
    onblur: () => { addTag(); renderTagMenu() },
    onkeydown: (event) => {
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault()
        if (!menuItems.length) return
        const step = event.key === 'ArrowDown' ? 1 : -1
        menuIndex = (menuIndex + step + menuItems.length + (menuIndex < 0 && step < 0 ? 1 : 0)) % menuItems.length
        paintTagMenu()
      } else if (event.key === 'Enter' || event.key === ',') {
        event.preventDefault()
        addTag(menuItems[menuIndex]?.tag)
      } else if (event.key === 'Escape') {
        tagInput.value = ''
        tagInput.blur()
      } else if (event.key === 'Backspace' && !tagInput.value) {
        removeTag(notes.get(openId)?.tags.at(-1))
      }
    },
  })
  const tagChips = h('span.chips')
  const tagRow = h('div.tags', {}, tagChips, h('span.tag-field', {}, tagInput, tagMenu))
  const empty = h('div.empty', {}, h('p', {}, 'No note selected.'), h('button.primary', { type: 'button', onclick: () => newNote() }, 'New note'))
  const deleteButton = h('button.danger', { type: 'button', onclick: () => deleteOpen() }, 'Delete')
  const pane = h('main.pane', {},
    h('header.bar', {},
      h('button.back', { type: 'button', 'aria-label': 'Back to the list', onclick: () => select(null) }, '‹ Notes'),
      h('span.spacer'),
      h('button', { type: 'button', title: 'Search in this note (Ctrl+F)', onclick: () => editor.toggleSearch() }, 'Find'),
      h('button', { type: 'button', onclick: () => showHistory() }, 'History'),
      attachments(notes, () => openId),
      deleteButton,
    ),
    banner,
    h('div.heading', {}, titleInput, tagRow, backlinks),
    editorHost,
  )
  const shell = h('div.shell', {},
    h('aside.sidebar', {},
      updateBar,
      h('header.bar', {}, h('button.grow', { type: 'button', onclick: () => openSearch(null) }, 'New search'), h('button.primary.grow', { type: 'button', onclick: () => newNote() }, 'New note')),
      searchBox,
      tagBar,
      selectBar,
      list,
      appMenu('notes'),
      h('footer.bar', {}, status, h('span.spacer'), h('button.link', { type: 'button', onclick: () => showSettings() }, 'Settings')),
    ),
    pane,
    empty,
    toast,
  )

  const images = noteImages(notes, () => openId)
  images.failed = (message) => say(`The picture could not be added. ${message}`)
  images.missed = (message) => say(message)
  const editor = createEditor(editorHost, {
    onChange: scheduleSave,
    images,
    links: {
      targets: () =>
        notes.list().filter((note) => note.id !== openId).map((note) => ({ id: note.id, title: note.title, detail: note.untitled ? note.preview.slice(0, 40) : undefined })),
      title: (id) => notes.get(id)?.title ?? null,
      create(title) {
        inBin = false
        return notes.create({ title })
      },
      open(id) {
        if (notes.get(id)) select(id)
        else say('The note this link pointed to has been deleted.')
      },
    },
  })

  function renderBacklinks() {
    const from = openId ? notes.linkingTo(openId) : []
    backlinks.classList.toggle('hidden', !from.length)
    backlinks.replaceChildren('Linked from ', ...from.flatMap((other, i) => [i ? ', ' : '', h('button.link', { type: 'button', onclick: () => select(other.id) }, other.title)]))
  }

  function save() {
    clearTimeout(saveTimer)
    if (openId && notes.get(openId)) notes.patch(openId, { title: titleInput.value, text: editor.text() })
    tellUnsent()
  }
  notes.flush = save

  function addTag(chosen) {
    const tag = cleanTag(chosen ?? tagInput.value)
    tagInput.value = ''
    const note = openId && notes.get(openId)
    if (tag && note && !note.tags.includes(tag)) notes.patch(openId, { tags: [...note.tags, tag] })
    renderTags()
  }

  /** The suggestions under the tag field: known tags that match what is typed, and the new one. */
  function renderTagMenu() {
    const note = openId && notes.get(openId)
    const typed = cleanTag(tagInput.value)
    menuItems = []
    if (note && document.activeElement === tagInput) {
      const known = notes.tags()
      menuItems = known.filter(({ tag }) => !note.tags.includes(tag) && tag.includes(typed))
      menuItems.sort((a, b) => b.tag.startsWith(typed) - a.tag.startsWith(typed))
      if (typed && !note.tags.includes(typed) && !known.some(({ tag }) => tag === typed)) menuItems.push({ tag: typed, isNew: true })
    }
    // Enter takes exactly what was typed unless the arrow keys chose something else.
    menuIndex = typed ? menuItems.findIndex(({ tag }) => tag === typed) : -1
    tagMenu.replaceChildren(
      ...menuItems.map(({ tag, count, isNew }) =>
        // mousedown, and not click, so that the field keeps the focus.
        h('li', { role: 'option', onmousedown: (event) => { event.preventDefault(); addTag(tag) } },
          isNew ? h('span', {}, 'Create ', h('strong', {}, tag)) : h('span', {}, tag),
          !isNew && h('span.count', {}, String(count)),
        ),
      ),
    )
    tagMenu.classList.toggle('hidden', !menuItems.length)
    tagInput.setAttribute('aria-expanded', String(menuItems.length > 0))
    paintTagMenu()
  }

  function paintTagMenu() {
    ;[...tagMenu.children].forEach((item, i) => {
      item.classList.toggle('active', i === menuIndex)
      item.setAttribute('aria-selected', String(i === menuIndex))
      if (i === menuIndex) item.scrollIntoView({ block: 'nearest' })
    })
  }

  /** The account's settings, applied to this page. */
  function applySettings() {
    const { typingAssistance } = notes.settings()
    editor.setTypingAssistance(typingAssistance)
    titleInput.spellcheck = typingAssistance
    titleInput.setAttribute('autocorrect', typingAssistance ? 'on' : 'off')
    titleInput.setAttribute('autocapitalize', typingAssistance ? 'sentences' : 'off')
  }

  function showSettings() {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const importPicker = h('input.hidden', { type: 'file', 'aria-label': 'Backup file', accept: '.txt,.json,.zip,application/zip,application/json,text/plain', onchange: () => { const [file] = importPicker.files; close(); if (file) showImport(file) } })
    dialog.append(importPicker)
    const assistance = h('input', { type: 'checkbox', onchange: () => { notes.setSetting('typingAssistance', assistance.checked); applySettings() } })
    assistance.checked = notes.settings().typingAssistance
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Settings'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {},
        h('label.option', {}, assistance, h('span', {}, h('strong', {}, 'Spelling and autocorrect'), h('span.hint', {}, 'Let the browser check spelling, correct and capitalise while you type. Applies to all your devices.'))),
        h('hr'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Import from Standard Notes'), h('span.hint', {}, 'Choose a decrypted backup: the zip, or the “Standard Notes Backup and Import File.txt” inside it.'))),
        h('button', { type: 'button', onclick: () => importPicker.click() }, 'Choose a backup…'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Export all notes'), h('span.hint', {}, 'An unencrypted ZIP with Markdown notes and a JSON file for saved searches and typing settings.'))),
        h('button', { type: 'button', onclick: () => { close(); exportNotes() } }, 'Export…'),
        h('hr'),
        accountSetting(),
        h('hr'),
        h('p.hint', {}, 'Signed in as ', h('strong', {}, session.username), ' on ', new URL(session.server).host),
      ),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
  }

  function exportNotes() {
    save()
    const all = notes.list()
    const zip = new Blob([notes.replica.export_zip()], { type: 'application/zip' })
    const link = h('a', { href: URL.createObjectURL(zip), download: `mysync-notes-${new Date().toISOString().slice(0, 10)}.zip` })
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 60000)
    say(`Exported ${all.length === 1 ? '1 note' : `${all.length} notes`}. The file is not encrypted: keep it somewhere safe.`)
  }

  const formDialog = (...form) => dialogIn(shell, ...form)

  /** Reads a backup, says what is in it, and imports it once that is confirmed. */
  async function showImport(file) {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const body = h('div.body', {}, h('p.hint', {}, 'Reading the backup…'))
    dialog.append(h('header.bar', {}, h('strong', {}, 'Import from Standard Notes'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')), body)
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    let backup, summary
    try {
      // Not read at all when it is larger than anything the core takes (import.rs, FILE_BYTES).
      if (file.size > 256 * 1024 * 1024) throw Error('This file is too large to be read here (over 256 MB).')
      const bytes = new Uint8Array(await file.arrayBuffer())
      // What the file holds and what would come of it is the core's to say.
      backup = core(() => read_backup(bytes, Date.now()))
      summary = notes.importSummary(backup)
    } catch (error) {
      body.replaceChildren(h('p.message', {}, error?.message || String(error)))
      return
    }
    body.replaceChildren(
      h('p', {}, summary.headline),
      h('ul.import-facts', {}, summary.facts.map((fact) => h('li', {}, fact))),
      h('p.hint', {}, 'Titles, tags, dates and links between notes are kept. Nothing is changed in Standard Notes.'),
      h('button.primary', { type: 'button', disabled: !summary.fresh, onclick: () => {
        save()
        const added = notes.importNotes(backup)
        backup.free()
        close()
        say(`Imported ${added === 1 ? '1 note' : `${added} notes`}.`)
      } }, summary.action),
    )
  }

  function removeTag(tag) {
    const note = openId && notes.get(openId)
    if (!tag || !note) return
    notes.patch(openId, { tags: note.tags.filter((t) => t !== tag) })
    renderTags()
  }

  /** The open note's tags, and the suggestions for the tag field. */
  function renderTags() {
    const note = openId && notes.get(openId)
    tagChips.replaceChildren(
      ...(note?.tags ?? []).map((tag) =>
        h('span.chip', {}, tag, h('button', { type: 'button', 'aria-label': `Remove tag ${tag}`, onclick: () => removeTag(tag) }, '×')),
      ),
    )
    renderTagMenu()
  }

  function openSearch(view) {
    searching = true
    editingView = view?.id ?? null
    builder.open(view?.query ?? null)
    viewName.value = view?.name ?? ''
    renderSearch()
    renderList()
    builder.focus()
  }

  function closeSearch() {
    searching = false
    editingView = null
    renderSearch()
    renderList()
  }

  function renderSearch() {
    searchBox.classList.toggle('hidden', !searching)
    searchTitle.textContent = editingView ? 'Edit view' : 'Search'
    saveViewButton.textContent = editingView ? 'Save view' : 'Save as view'
    saveViewButton.disabled = !viewName.value.trim() || describeQuery(builder.query).blank
    deleteViewButton.classList.toggle('hidden', !editingView)
  }

  function saveView() {
    const name = viewName.value.trim()
    if (!name || describeQuery(builder.query).blank) return
    viewId = notes.saveView(editingView, name, JSON.stringify(builder.query))
    tagFilter = null
    closeSearch()
  }

  function deleteView() {
    const view = notes.views().find(({ id }) => id === editingView)
    if (!view || !confirm(`Delete the view “${view.name}”?\n\nThe notes it shows are not touched.`)) return
    notes.deleteView(view.id)
    if (viewId === view.id) viewId = null
    closeSearch()
  }

  /** Whether the list shows the bin. */
  let inBin = false
  /** Choosing several notes: whether that is going on, which are chosen, and the one chosen last. */
  let selecting = false
  const picked = new Set()
  let lastPicked = null
  /** The notes the list is about, drawn or not. */
  let shownNotes = []
  const LIST_PAGE = 100
  let listChoice = ''
  let listPages = 1

  function renderList() {
    const all = notes.list()
    const bin = notes.bin()
    const tags = notes.tags()
    const views = notes.views().filter((view) => view.query)
    if (tagFilter && !tags.some(({ tag }) => tag === tagFilter)) tagFilter = null
    if (viewId && !views.some(({ id }) => id === viewId)) viewId = null
    const view = views.find(({ id }) => id === viewId)
    const row = (label, count, selected, choose, extra) =>
      h('li', { class: selected && !searching ? 'selected' : '' },
        h('button', { type: 'button', title: extra?.title, onclick: () => { searching = false; editingView = null; inBin = false; choose(); renderSearch(); renderList() } }, h('span.name', {}, label), h('span.count', {}, String(count))),
        extra?.edit && h('button.edit', { type: 'button', 'aria-label': `Edit the view ${label}`, onclick: extra.edit }, 'Edit'),
      )
    tagBar.replaceChildren(...[
      row('All notes', all.length, !tagFilter && !viewId && !inBin, () => { tagFilter = viewId = null }),
      views.length > 0 && h('li.label', {}, 'Views'),
      ...views.map((each) =>
        row(each.name, each.count, each.id === viewId, () => { tagFilter = null; viewId = each.id === viewId ? null : each.id }, { title: each.description, edit: () => openSearch(each) })),
      views.length > 0 && tags.length > 0 && h('li.label', {}, 'Tags'),
      ...tags.map(({ tag, count }) => row(`#${tag}`, count, tag === tagFilter, () => { viewId = null; tagFilter = tag === tagFilter ? null : tag })),
      (bin.length > 0 || inBin) && h('li.label', {}, 'Deleted'),
      (bin.length > 0 || inBin) && row('Bin', bin.length, inBin, () => { tagFilter = viewId = null; inBin = true }),
    ].filter(Boolean))
    const found = searching ? notes.matching(builder.query) : view ? notes.matching(view.query) : null
    const shown = inBin && !searching ? bin : all.filter((note) => (found ? found.has(note.id) : !tagFilter || note.tags.includes(tagFilter)))
    // A long list is drawn a page at a time; the page count starts over when the choice changes.
    const choice = JSON.stringify([searching && builder.query, viewId, tagFilter, inBin])
    if (choice !== listChoice) { listChoice = choice; listPages = 1; selecting = false }
    shownNotes = shown
    for (const id of [...picked]) if (!selecting || !shown.some((note) => note.id === id)) picked.delete(id)
    list.classList.toggle('selecting', selecting)
    renderSelectBar()
    const drawn = shown.slice(0, listPages * LIST_PAGE)
    list.replaceChildren(
      ...drawn.map((note) =>
        h('li', { class: selecting ? (picked.has(note.id) ? 'picked' : '') : note.id === openId ? 'selected' : '' },
          h('button', { type: 'button', ...(selecting && { role: 'checkbox', 'aria-checked': String(picked.has(note.id)) }), onclick: (event) => (selecting ? pick(note.id, event.shiftKey) : select(note.id)) },
            h('span', { class: note.untitled ? 'title untitled' : 'title' }, note.title),
            note.preview && h('span.preview-line', {}, note.preview),
            h('span.meta', {},
              note.conflictOf && h('span.badge', {}, 'Conflict copy'),
              when(note.updatedAt),
              note.tags.map((tag) => h('span.tag', {}, ` #${tag}`)),
              note.unsent && h('span.unsent', { title: 'Not yet on the server' }, ' ●'),
            ),
          ),
        ),
      ),
    )
    if (inBin && !searching && shown.length) {
      list.prepend(h('li.bin-head', {},
        h('span', {}, 'Notes stay here until you empty the bin.'),
        h('button.danger', { type: 'button', onclick: () => emptyBin() }, 'Empty bin')))
    }
    if (shown.length > drawn.length) {
      list.append(h('li.more', {}, h('button', { type: 'button', onclick: () => { listPages += 1; renderList() } },
        `Show more (${shown.length - drawn.length} not shown)`)))
    }
    if (!shown.length) list.append(h('li.none', {}, inBin && !searching ? 'The bin is empty.' : all.length ? 'No note matches.' : notes.fetching ? 'Fetching your notes…' : 'No notes yet.'))
  }

  function renderSelectBar() {
    const some = picked.size > 0
    const ids = () => [...picked]
    const done = (text) => { selecting = false; renderList(); if (text) say(text) }
    const action = (label, run, kind = '') => h(`button${kind}`, { type: 'button', disabled: !some, onclick: run }, label)
    selectBar.classList.toggle('hidden', !shownNotes.length)
    if (!selecting) {
      selectBar.replaceChildren(
        h('span', {}, howMany(shownNotes.length)),
        h('span.spacer'),
        h('button.link', { type: 'button', onclick: () => { save(); selecting = true; lastPicked = null; renderList() } }, 'Select'),
      )
      return
    }
    const all = picked.size === shownNotes.length
    selectBar.replaceChildren(
      h('div.selectbar-row', {},
        h('strong', { role: 'status' }, `${picked.size} selected`),
        h('button.link', { type: 'button', onclick: () => { if (all) picked.clear(); else for (const note of shownNotes) picked.add(note.id); renderList() } }, all ? 'Select none' : `Select all ${shownNotes.length}`),
        h('span.spacer'),
        h('button.link', { type: 'button', onclick: () => done() }, 'Done'),
      ),
      h('div.selectbar-row', {}, inBin && !searching
        ? action('Restore', () => done(`${howMany(notes.restoreAll(ids()))} restored.`))
        : [
          action('Delete', () => {
            if (picked.has(openId)) { clearTimeout(saveTimer); openId = null; select(null) }
            done(`${howMany(notes.trashAll(ids()))} moved to the bin.`)
          }, '.danger'),
          action('Add tag', () => tagPicked(true)),
          action('Remove tag', () => tagPicked(false)),
        ]),
    )
  }

  /** Ticks a note, or unticks it; with Shift, everything between it and the one before. */
  function pick(id, range) {
    const at = (which) => shownNotes.findIndex((note) => note.id === which)
    if (range && lastPicked && at(lastPicked) >= 0) {
      const [from, to] = [at(lastPicked), at(id)].sort((a, b) => a - b)
      for (const note of shownNotes.slice(from, to + 1)) picked.add(note.id)
    } else if (picked.has(id)) picked.delete(id)
    else picked.add(id)
    lastPicked = id
    renderList()
  }

  /** Asks for a tag, and adds it to the chosen notes or takes it off them. */
  function tagPicked(add) {
    const ids = [...picked]
    const chosen = shownNotes.filter((note) => picked.has(note.id))
    const known = add ? notes.tags().map(({ tag }) => tag) : [...new Set(chosen.flatMap((note) => note.tags))].sort()
    if (!add && !known.length) return say('The selected notes have no tags.')
    const field = add
      ? h('input', { type: 'text', required: true, list: 'bulk-tags', autocapitalize: 'none', autocomplete: 'off', spellcheck: 'false' })
      : h('select', {}, known.map((tag) => h('option', { value: tag }, `#${tag}`)))
    formDialog(`${add ? 'Add a tag to' : 'Remove a tag from'} ${howMany(ids.length)}`, [
      h('label', {}, 'Tag', field),
      add && h('datalist', { id: 'bulk-tags' }, known.map((tag) => h('option', { value: tag }))),
    ].filter(Boolean), add ? 'Add tag' : 'Remove tag', (message) => {
      const tag = cleanTag(field.value)
      if (!tag) {
        message.textContent = 'Type a tag.'
        return false
      }
      const changed = notes.tagAll(ids, tag, add)
      selecting = false
      renderList()
      say(add ? `#${tag} added to ${howMany(changed)}.` : `#${tag} removed from ${howMany(changed)}.`)
    })
    field.focus()
  }

  function renderBanner() {
    const note = openId && notes.get(openId)
    deleteButton.classList.toggle('hidden', !!note?.trashedAt)
    banner.classList.toggle('hidden', !note?.conflictOf && !note?.trashedAt)
    if (note?.trashedAt) {
      banner.replaceChildren(h('strong', {}, 'In the bin. '), 'This note was deleted; it is kept until the bin is emptied. ',
        h('button.link', { type: 'button', onclick: () => restoreOpen() }, 'Restore'))
      return
    }
    if (!note?.conflictOf) return
    const original = notes.get(note.conflictOf)
    banner.replaceChildren(
      h('strong', {}, 'Conflict copy. '),
      'This note was changed on two devices at once and the changes could not be combined. This is the version from this device; ',
      original
        ? h('button.link', { type: 'button', onclick: () => select(original.id) }, `“${original.title}”`)
        : 'the other note',
      ' has the other one. Copy over what you want to keep, then delete this copy.',
    )
  }

  function select(id) {
    save()
    const same = Boolean(id && id === openId && notes.get(id))
    if (!same) images.clear()
    openId = id && notes.get(id) ? id : null
    shell.dataset.open = openId ? 'note' : 'list'
    if (openId) {
      const note = notes.get(openId)
      // The note that is open keeps its editor, and with it the pictures
      // that are on their way into it: only what differs is brought in.
      if (same) editor.merge(note.text)
      else editor.open(note.text)
      titleInput.value = note.ownTitle
      tagInput.value = ''
    } else {
      // No note is open: back at the list, or the note was deleted, here
      // or elsewhere. The editor lets go of its text, and with it of the
      // places kept for pictures that are still on their way. One that
      // arrived in a text nobody sees would not be saved (`save` has no
      // note to write to) and be gone, unsaid, when the note is opened
      // again; as it is, the editor says what became of it.
      editor.open('')
    }
    renderList()
    renderBanner()
    renderTags()
    renderBacklinks()
  }

  function newNote() {
    save()
    const id = notes.create({ tags: tagFilter && !searching ? [tagFilter] : [] })
    select(id)
    titleInput.focus()
  }

  function deleteOpen() {
    if (!openId) return
    const note = notes.get(openId)
    save()
    clearTimeout(saveTimer)
    const id = openId
    openId = null
    notes.trash(id)
    select(null)
    if (notes.get(id)) say(`“${note.title}” is in the bin.`)
  }

  function restoreOpen() {
    if (!openId) return
    save()
    notes.restore(openId)
    if (!notes.bin().length) inBin = false
    say('Restored.')
    renderList()
    renderBanner()
  }

  function emptyBin() {
    const bin = notes.bin()
    const many = bin.length === 1 ? 'the note' : `the ${bin.length} notes`
    if (!bin.length || !confirm(`Delete ${many} in the bin for good?\n\nThis cannot be undone.`)) return
    if (bin.some((note) => note.id === openId)) {
      clearTimeout(saveTimer)
      openId = null
    }
    notes.emptyBin()
    inBin = false
    select(openId)
  }

  async function showHistory() {
    if (!openId) return
    save()
    const id = openId
    const dialog = h('dialog.history')
    const close = () => dialog.remove()
    dialog.append(h('header.bar', {}, h('strong', {}, 'History'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')), h('p.hint', {}, 'Loading…'))
    shell.append(dialog)
    dialog.showModal()
    dialog.addEventListener('close', close)
    try {
      const versions = await notes.history(id)
      const preview = h('div.preview')
      const restore = h('button.primary', { type: 'button', disabled: true }, 'Restore this version')
      let chosen = null
      restore.addEventListener('click', () => {
        if (!chosen || openId !== id) return
        titleInput.value = chosen.ownTitle
        editor.merge(chosen.text)
        save()
        notes.patch(id, { tags: chosen.tags })
        renderTags()
        close()
      })
      const items = versions.map((version) =>
        h('li', {},
          h('button', { type: 'button', onclick: (event) => {
            chosen = version.note
            preview.replaceChildren(
              ...(version.note
                ? [
                    h('div', { class: version.note.untitled ? 'title untitled' : 'title' }, version.note.title),
                    version.note.tags.length ? h('div.tags-line', {}, version.note.tags.map((tag) => h('span.chip', {}, tag))) : null,
                    // Links are shown by the current title of their target, as in the editor; a picture by its name.
                    h('pre', {}, version.note.text
                      .replace(/!\[([^\[\]\n]*)\]\(mysync-file:[0-9a-f-]{36}\)/g, (whole, name) => `[picture: ${name}]`)
                      .replace(/\[\[([0-9a-f-]{36})\]\]/g, (whole, target) => `[[${notes.get(target)?.title ?? 'deleted note'}]]`)),
                  ]
                : [h('p.hint', {}, version.deleted ? 'The note was deleted here.' : 'This version cannot be read.')]),
            )
            restore.disabled = !version.note
            for (const item of items) item.classList.toggle('selected', item === event.currentTarget.parentElement)
          } }, h('span', {}, new Date(version.at).toLocaleString()), h('span.what', {}, version.what)),
        ),
      )
      dialog.lastChild.replaceWith(
        versions.length
          ? h('div.versions', {}, h('ul', {}, items), h('div.detail', {}, preview, restore))
          : h('p.hint', {}, 'This note has not reached the server yet.'),
      )
    } catch (error) {
      dialog.lastChild.textContent = `The history could not be loaded: ${error.message}`
    }
  }

  let toastTimer = null
  function say(text) {
    toast.textContent = text
    toast.classList.remove('hidden')
    clearTimeout(toastTimer)
    toastTimer = setTimeout(() => toast.classList.add('hidden'), 8000)
  }

  notes.addEventListener('change', () => { renderList(); renderBanner(); tellUnsent() })
  notes.addEventListener('status', () => tellUnsent())
  notes.addEventListener('fetching', () => renderList())
  notes.addEventListener('synced', ({ detail: outcome }) => {
    if (openId && !notes.get(openId)) {
      // Deleted on another device.
      openId = null
      select(null)
    } else if (openId && outcome.changed.includes(openId)) {
      const note = notes.get(openId)
      editor.merge(note.text)
      if (titleInput.value !== note.ownTitle) titleInput.value = note.ownTitle
    }
    renderList()
    renderBanner()
    renderTags()
    renderBacklinks()
    editor.refreshLinks()
    applySettings()
    if (outcome.note_notice) say(outcome.note_notice)
  })
  notes.addEventListener('signedout', async () => {
    // The session ended on the server. The notes stay in this browser,
    // unsent changes included, and sync again after signing in.
    save()
    notes.stop()
    releaseTab()
    await notes.writes
    records.close()
    leaveSignedOut('mysync', session)
  })
  document.addEventListener('visibilitychange', () => document.visibilityState === 'hidden' && save())
  window.addEventListener('pagehide', save)

  claimTab(session, async () => {
    save()
    notes.stop()
    showTakenOver('mysync')
    // The tab that took over waits for this: what an upload left on the
    // server is removed only once all this tab knew of it is stored
    // (`alone` in storage.js).
    await notes.writes
    records.close()
  })

  notes.convertTitleLinks()
  show(shell)
  select(null)
  applySettings()
  notes.start()
  // For tests and for debugging in the console.
  window.mysync = { notes, editor }
}

const howMany = (n) => `${n} note${n === 1 ? '' : 's'}`

function when(ms) {
  const date = new Date(ms)
  const today = new Date().toDateString() === date.toDateString()
  return today ? date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : date.toLocaleDateString()
}

startApp({ app: 'mysync', open: openNotes, signIn: showSignIn })
