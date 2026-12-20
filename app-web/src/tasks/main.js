import { attachments, tidyAttachments } from '../attachments.js'
import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { h } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { saveSession, setUnsent } from '../storage.js'
import { claimTab, releaseTab } from '../tab.js'
import { updateNotice } from '../update.js'
import { Tasks, dayText, today, whenText } from './tasks.js'

function showSignIn(last, notice = '') {
  show(signInForm({
    here: 'tasks',
    title: 'mytasks',
    intro: 'Your tasks, kept in your mysync account. Sign in with the same server, username and password as for your notes.',
    last,
    notice,
    async enter(server, username, password, code) {
      const session = await signIn(server, username, password, code)
      saveSession(session)
      await openTasks(session)
    },
  }))
}

const UNITS = [['day', 'days'], ['week', 'weeks'], ['month', 'months'], ['year', 'years']]

async function openTasks(session) {
  const { records, model: tasks } = await openStored(Tasks, session, 'mytasks', 'tasks')

  /** What the pane shows: 'today', 'upcoming', 'bin', or a list (`{ list }`, the inbox being ''). */
  let view = 'today'
  let showDone = false
  /** Whether a list shows the tasks that show from a later day too. */
  let showLater = false
  /** While a task is being written: `{ changed, save, close }`. */
  let editing = null
  tasks.hasDraft = () => editing?.changed?.() ?? false
  /** The day the screen was last drawn for; it is drawn again when the day turns. */
  let drawnOn = today()
  // A task that is being typed and not yet saved counts as unsent too, so
  // that signing out elsewhere on the site warns about it.
  const tellUnsent = () => setUnsent('mytasks', tasks.unsent + (editing?.changed() ? 1 : 0))

  const status = statusButton(tasks)
  const views = h('ul.views')
  const toast = h('div.toast.hidden', { role: 'status' })
  const heading = h('h2')
  const renameButton = h('button', { type: 'button', onclick: () => renameList() }, 'Rename')
  const deleteListButton = h('button.danger', { type: 'button', onclick: () => deleteList() }, 'Delete list')
  const emptyBinButton = h('button.danger', { type: 'button', onclick: () => emptyBin() }, 'Empty bin')
  const addInput = h('input', { type: 'text', name: 'title', placeholder: 'Add a task', 'aria-label': 'Add a task', autocomplete: 'off', maxlength: '500' })
  const addMessage = h('p.message', { role: 'status' })
  const addForm = h('form.add', { onsubmit: (event) => { event.preventDefault(); add() } }, addInput, h('button.primary', { type: 'submit' }, 'Add'))
  const items = h('ul.tasks')
  const pane = h('main.pane', {},
    h('header.bar', {},
      h('button.back', { type: 'button', 'aria-label': 'Back to the lists', onclick: () => { shell.dataset.open = 'list' } }, '‹ Lists'),
      heading,
      h('span.spacer'),
      renameButton,
      deleteListButton,
      emptyBinButton,
    ),
    h('div.sheet', {}, addForm, addMessage, items),
  )
  const shell = h('div.shell', { 'data-open': 'note' },
    h('aside.sidebar', {},
      updateNotice('mytasks', async () => { editing?.close(); await tasks.writes }),
      views,
      appMenu('tasks'),
      h('footer.bar', {}, status, h('span.spacer'), h('button.link', { type: 'button', onclick: () => showSettings() }, 'Settings')),
    ),
    pane,
    toast,
  )

  const listOf = (id) => tasks.lists().find((list) => list.id === id)
  const sameView = (a, b) => (typeof a === 'string' || typeof b === 'string' ? a === b : a.list === b.list)

  function renderViews() {
    const lists = tasks.lists()
    const binned = tasks.bin().length
    const entry = (target, name, count) =>
      h('li', { class: sameView(view, target) ? 'selected' : '' },
        h('button', { type: 'button', onclick: () => open(target) }, h('span.name', {}, name), h('span.count', {}, count || '')))
    views.replaceChildren(
      entry('today', 'Today', tasks.due().length),
      entry('upcoming', 'Upcoming', tasks.upcoming().length),
      h('li.label', {}, 'Lists'),
      entry({ list: '' }, 'Inbox', tasks.tasksIn('').length),
      ...lists.map((list) => entry({ list: list.id }, list.name, list.open)),
      h('li.new', {}, h('button', { type: 'button', onclick: () => newList() }, '+ New list')),
      ...(binned ? [entry('bin', 'Bin', binned)] : []),
    )
  }

  /** One task in the pane. `where` says whether to name its list. */
  function row(task, { where = false } = {}) {
    const done = !!task.doneAt
    // Not to do yet: it shows from a day that is still to come.
    const later = !done && !!task.from && task.from > drawnOn
    const meta = []
    if (later) meta.push(h('span.from', {}, `From ${dayText(task.from, drawnOn)}`))
    if (task.due && !done) meta.push(h('span', { class: task.due < drawnOn ? 'due late' : 'due' }, dayText(task.due, drawnOn)))
    if (done) meta.push(h('span', {}, `Done ${new Date(task.doneAt).toLocaleDateString()}`))
    if (task.repeatText) meta.push(h('span', {}, task.repeatText))
    if (where) meta.push(h('span', {}, listOf(task.list)?.name || 'Inbox'))
    const waiting = !done && task.waitingFor.length > 0
    if (waiting) meta.push(h('span.after', {}, `After: ${task.waitingFor.join(', ')}`))
    const tick = h('button.tick', { type: 'button', role: 'checkbox', 'aria-checked': String(done), 'aria-label': `${done ? 'Not done' : 'Done'}: ${task.title}`, onclick: () => (done ? reopen(task) : complete(task)) })
    return h('li', { class: done ? 'done' : [later && 'later', waiting && 'waiting'].filter(Boolean).join(' ') },
      tick,
      h('button.what', { type: 'button', onclick: () => edit(task.id) },
        h('span.title', {}, task.conflictOf && h('span.badge', {}, 'Conflict copy'), task.title),
        h('span.meta', {}, task.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), ...meta.flatMap((part, at) => (at ? [' · ', part] : [part]))),
      ),
    )
  }

  // In place of "nothing here" while the tasks are still on their way to this browser.
  const fetchingText = 'Fetching your tasks…'

  function renderPane() {
    drawnOn = today()
    const list = typeof view === 'object' ? view.list : null
    const named = list ? listOf(list) : null
    heading.textContent = view === 'today' ? 'Today' : view === 'upcoming' ? 'Upcoming' : view === 'bin' ? 'Bin' : named?.name || 'Inbox'
    renameButton.classList.toggle('hidden', !named)
    deleteListButton.classList.toggle('hidden', !named)
    emptyBinButton.classList.toggle('hidden', view !== 'bin')
    addForm.classList.toggle('hidden', view === 'bin' || view === 'upcoming')
    addInput.placeholder = view === 'today' ? 'Add a task for today' : 'Add a task'
    let rows
    if (view === 'bin') {
      rows = tasks.bin().map((task) =>
        h('li.binned', {},
          h('span.what', {}, h('span.title', {}, task.title), h('span.meta', {}, `Deleted ${new Date(task.trashedAt).toLocaleDateString()}`)),
          h('button', { type: 'button', 'aria-label': `Restore: ${task.title}`, onclick: () => restore(task) }, 'Restore')))
      if (!rows.length) rows.push(h('li.none', {}, 'The bin is empty.'))
    } else if (list === null) {
      const found = view === 'today' ? tasks.due() : tasks.upcoming()
      rows = found.map((task) => row(task, { where: true }))
      if (!rows.length) rows.push(h('li.none', {}, tasks.fetching ? fetchingText : view === 'today' ? 'Nothing is due today.' : 'Nothing is coming up.'))
    } else {
      rows = tasks.tasksIn(list).map((task) => row(task))
      if (!rows.length) rows.push(h('li.none', {}, tasks.fetching ? fetchingText : 'Nothing to do here.'))
      const later = tasks.laterIn(list)
      if (later.length) {
        rows.push(h('li.more', {}, h('button', { type: 'button', 'aria-expanded': String(showLater), onclick: () => { showLater = !showLater; renderPane() } }, `${showLater ? 'Hide' : 'Show'} later (${later.length})`)))
        if (showLater) rows.push(...later.map((task) => row(task)))
      }
      const done = tasks.doneIn(list)
      if (done.length) {
        rows.push(h('li.more', {}, h('button', { type: 'button', 'aria-expanded': String(showDone), onclick: () => { showDone = !showDone; renderPane() } }, `${showDone ? 'Hide' : 'Show'} done (${done.length})`)))
        if (showDone) rows.push(...done.map((task) => row(task)))
      }
    }
    items.replaceChildren(...rows)
  }

  function render() {
    // A list that was deleted, here or on another device: back to the inbox.
    if (typeof view === 'object' && view.list && !listOf(view.list)) view = { list: '' }
    if (view === 'bin' && !tasks.bin().length) view = 'today'
    renderViews()
    renderPane()
  }

  function open(target) {
    view = target
    showDone = false
    showLater = false
    addMessage.textContent = ''
    shell.dataset.open = 'note'
    render()
  }

  /** Runs something the core may refuse; says why when it does. True when it went through. */
  function attempt(action, message = null) {
    try {
      action()
      return true
    } catch (error) {
      const why = error?.message || String(error)
      if (message) message.textContent = why
      else say(why)
      return false
    }
  }

  function add() {
    if (!addInput.value.trim()) return
    addMessage.textContent = ''
    const typed = { title: addInput.value, list: typeof view === 'object' ? view.list : '', due: view === 'today' ? today() : '' }
    if (attempt(() => tasks.saveTask(null, typed), addMessage)) addInput.value = ''
    addInput.focus()
  }

  function complete(task) {
    if (!attempt(() => tasks.complete(task.id))) return
    const now = tasks.task(task.id)
    say(now?.due && task.repeat ? `“${task.title}” is due again ${whenText(now.due)}.` : `“${task.title}” is done.`,
      ['Undo', () => attempt(() => tasks.untick(task))])
  }

  const reopen = (task) => attempt(() => tasks.reopen(task.id))

  function restore(task) {
    if (attempt(() => tasks.restoreTask(task.id))) say(`“${task.title}” is back in ${listOf(tasks.task(task.id)?.list)?.name || 'the inbox'}.`)
  }

  function emptyBin() {
    const n = tasks.bin().length
    if (!n || !confirm(`Delete ${howMany(n)} for good?\n\nThis cannot be undone.`)) return
    if (attempt(() => tasks.emptyBin())) say(`${howMany(n)} deleted for good.`)
  }

  /** A small dialog that asks for a list's name; `save(name)` may refuse it. */
  function askName(title, name, action, save) {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const input = h('input', { type: 'text', name: 'name', 'aria-label': 'Name of the list', value: name, maxlength: '100', autocomplete: 'off' })
    const message = h('p.message', { role: 'status' })
    const onsubmit = (event) => {
      event.preventDefault()
      if (attempt(() => save(input.value), message)) close()
    }
    dialog.append(
      h('header.bar', {}, h('strong', {}, title), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('form.body.fields', { onsubmit }, input, message, h('button.primary', { type: 'submit' }, action)),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    input.select()
  }

  const newList = () => askName('New list', '', 'Make the list', (name) => open({ list: tasks.saveList(null, name) }))

  function renameList() {
    const list = listOf(view.list)
    if (list) askName('Rename list', list.name, 'Rename', (name) => tasks.saveList(list.id, name))
  }

  function deleteList() {
    const list = listOf(view.list)
    if (!list) return
    const inside = list.open + tasks.laterIn(list.id).length + tasks.doneIn(list.id).length
    if (inside && !confirm(`Delete the list “${list.name}”?\n\nIts ${howMany(inside)} go to the bin.`)) return
    if (attempt(() => tasks.deleteList(list.id))) say(inside ? `“${list.name}” is deleted; ${howMany(inside)} went to the bin.` : `“${list.name}” is deleted.`)
  }

  /** The form a task is changed in. */
  function edit(id) {
    const task = tasks.task(id)
    if (!task) return
    editing?.close()
    const dialog = h('dialog.settings.task')
    const title = h('input', { type: 'text', name: 'title', value: task.title, maxlength: '500', autocomplete: 'off' })
    const notes = h('textarea', { name: 'notes', rows: '4' }, task.notes)
    const list = h('select', { name: 'list' }, [{ id: '', name: 'Inbox' }, ...tasks.lists()].map((each) => h('option', { value: each.id, selected: each.id === task.list }, each.name)))
    const due = h('input', { type: 'date', name: 'due', value: task.due || '' })
    const showFrom = h('input', { type: 'date', name: 'showFrom', value: task.from || '' })
    const unit = h('select', { name: 'unit', 'aria-label': 'Repeats' },
      h('option', { value: '' }, 'Does not repeat'),
      UNITS.map(([value, name]) => h('option', { value, selected: task.repeat?.unit === value }, `Every … ${name}`)))
    const every = h('input', { type: 'number', name: 'every', 'aria-label': 'Every so many', min: '1', max: '999', value: String(task.repeat?.every || 1) })
    const from = h('select', { name: 'from', 'aria-label': 'Counted from' },
      h('option', { value: 'due' }, 'on fixed days'),
      h('option', { value: 'done', selected: !!task.repeat?.afterDone }, 'after it is done'))
    const rhythm = h('span.rhythm', {}, every, from)
    const showRhythm = () => rhythm.classList.toggle('hidden', !unit.value)
    unit.addEventListener('change', () => {
      // A task that repeats needs a day to start from.
      if (unit.value && !due.value) due.value = today()
      showRhythm()
    })
    showRhythm()
    // What it waits for: the tasks chosen, and a box to find another in.
    const listName = (each) => listOf(each.list)?.name || 'Inbox'
    let after = task.after.filter((each) => tasks.task(each))
    const chosen = h('ul.chosen')
    const find = h('input', { type: 'search', name: 'find', placeholder: 'Find a task to wait for', 'aria-label': 'Find a task to wait for', autocomplete: 'off' })
    const found = h('ul.found')
    const showAfter = () => {
      // One deleted for good meanwhile, on another device, is waited for no more.
      after = after.filter((each) => tasks.task(each))
      chosen.replaceChildren(...after.map((each) => {
        const first = tasks.task(each)
        const state = first.trashedAt ? 'in the bin' : first.doneAt ? 'done' : first.repeat ? 'repeats, so it is not waited for' : ''
        return h('li', { class: state ? 'free' : '' },
          h('span.name', {}, first.title, state && h('span.hint', {}, ` (${state})`)),
          h('button', { type: 'button', 'aria-label': `Do not wait for: ${first.title}`, onclick: () => { after = after.filter((other) => other !== each); showAfter(); tellUnsent() } }, 'Remove'))
      }))
      const words = find.value.trim().toLowerCase()
      const fits = (each) => each.id !== id && !each.repeat && !after.includes(each.id) && each.title.toLowerCase().includes(words)
      const offered = words ? tasks.open().filter(fits) : []
      found.replaceChildren(
        ...offered.slice(0, 8).map((each) =>
          h('li', {}, h('button', { type: 'button', onclick: () => { after = [...after, each.id]; find.value = ''; showAfter(); tellUnsent(); find.focus() } },
            h('span.name', {}, each.title), h('span.hint', {}, listName(each))))),
        ...(words && !offered.length ? [h('li.none', {}, 'No task to do with that in its title.')] : []),
      )
    }
    find.addEventListener('input', (event) => { event.stopPropagation(); showAfter() })
    // Enter in the box takes the first task found, and does not save the form.
    find.addEventListener('keydown', (event) => {
      if (event.key !== 'Enter') return
      event.preventDefault()
      found.querySelector('button')?.click()
    })
    showAfter()
    const message = h('p.message', { role: 'status' })
    const typed = () => ({
      after,
      title: title.value,
      notes: notes.value,
      list: list.value,
      due: due.value,
      from: showFrom.value,
      repeat: unit.value ? { every: Number(every.value) || 0, unit: unit.value, afterDone: from.value === 'done' } : null,
    })
    const before = JSON.stringify(typed())
    const close = () => {
      if (editing?.dialog === dialog) editing = null
      dialog.remove()
      tellUnsent()
    }
    const cancel = () => {
      if (editing.changed() && !confirm('Discard what you typed?')) return
      close()
    }
    const onsubmit = (event) => {
      event.preventDefault()
      if (!editing.changed() || attempt(() => tasks.saveTask(id, typed()), message)) close()
    }
    const remove = () => {
      close()
      if (attempt(() => tasks.trashTask(id))) say(`“${task.title}” is in the bin.`, ['Undo', () => attempt(() => tasks.restoreTask(id))])
    }
    editing = {
      dialog,
      changed: () => JSON.stringify(typed()) !== before,
      // Leaves the form without the user's say (the page closes, the site
      // is signed out): what was typed is kept if the core will take it.
      close: () => {
        if (editing.changed()) attempt(() => tasks.saveTask(id, typed()), message)
        close()
      },
    }
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Task'), h('span.spacer'), h('button', { type: 'button', onclick: cancel }, 'Close')),
      h('form.body.fields', { onsubmit, oninput: tellUnsent },
        task.conflictOf && h('p.hint', {}, 'A conflict copy: this task was changed on two devices at once and both versions were kept. Keep the right one and delete the other.'),
        h('label', {}, 'Title', title),
        h('label', {}, 'Notes', notes),
        attachments(tasks, () => id),
        h('label', {}, 'List', list),
        h('label', {}, 'Due', due),
        h('label', {}, 'Show from', showFrom, h('span.hint', {}, 'Until that day it is kept out of Today and its list, and waits under Upcoming.')),
        h('label', {}, 'Repeats', h('span.repeat', {}, unit, rhythm)),
        h('div.after', { role: 'group', 'aria-label': 'Waiting for' }, h('span', {}, 'Waiting for'), chosen, find, found),
        task.inLoop && h('p.hint', {}, 'This task waits for one that waits for it, so neither holds the other. Remove one of the two to set that right.'),
        task.blocks.length > 0 && h('p.hint', {}, `Waiting for this one: ${task.blocks.join(', ')}.`),
        task.lastDone && h('p.hint', {}, `Last done ${whenText(task.lastDone)}.`),
        message,
        h('div.actions', {}, h('button.danger', { type: 'button', onclick: remove }, 'Delete'), h('span.spacer'), h('button', { type: 'button', onclick: cancel }, 'Cancel'), h('button.primary', { type: 'submit' }, 'Save')),
      ),
    )
    shell.append(dialog)
    // Escape asks before it throws away what was typed.
    dialog.addEventListener('cancel', (event) => { event.preventDefault(); cancel() })
    dialog.showModal()
    title.focus()
  }

  function showSettings() {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Settings'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {},
        h('div.option', {}, h('span', {}, h('strong', {}, 'Export all tasks'), h('span.hint', {}, 'A .json file with every list and task, done ones included, readable without mysync. Keep one somewhere that is not this browser or your server.'))),
        h('button', { type: 'button', onclick: () => { close(); exportTasks() } }, 'Export…'),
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

  function exportTasks() {
    const json = tasks.exportJson()
    const { inbox, lists } = JSON.parse(json)
    const n = lists.reduce((sum, list) => sum + list.tasks.length, inbox.length)
    const link = h('a', { href: URL.createObjectURL(new Blob([json], { type: 'application/json' })), download: `mytasks-${new Date().toISOString().slice(0, 10)}.json` })
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 60000)
    say(`Exported ${howMany(n)}. The file is not encrypted: keep it somewhere safe.`)
  }

  let toastTimer = null
  /** Says something for a while; `action` is `[name, run]`, a button to go with it. */
  function say(text, action = null) {
    toast.replaceChildren(text)
    if (action) toast.append(h('button.link', { type: 'button', onclick: () => { toast.classList.add('hidden'); action[1]() } }, action[0]))
    toast.classList.remove('hidden')
    clearTimeout(toastTimer)
    toastTimer = setTimeout(() => toast.classList.add('hidden'), 8000)
  }

  /** Stops the work on the tasks and waits until all of it is stored. */
  async function shut() {
    editing?.close()
    clearInterval(dayTimer)
    tasks.stop()
    releaseTab()
    await tasks.writes
    records.close()
  }

  tasks.addEventListener('change', () => { render(); tellUnsent() })
  tasks.addEventListener('status', () => tellUnsent())
  tasks.addEventListener('fetching', () => render())
  tasks.addEventListener('synced', ({ detail: outcome }) => {
    render()
    if (outcome.task_notice) say(outcome.task_notice)
  })
  tasks.addEventListener('signedout', async () => {
    // The session ended on the server, as it does when the password is
    // changed. The tasks stay in this browser, unsent changes included,
    // and sync again after signing in.
    await shut()
    leaveSignedOut('mytasks', session)
  })
  window.addEventListener('pagehide', () => editing?.close())
  // What is due today is another thing tomorrow.
  const newDay = () => document.visibilityState === 'visible' && drawnOn !== today() && render()
  document.addEventListener('visibilitychange', newDay)
  const dayTimer = setInterval(newDay, 60 * 1000)

  claimTab(session, async () => {
    await shut()
    showTakenOver('mytasks')
  }, 'mytasks')

  show(shell)
  render()
  tidyAttachments(tasks)
  tasks.start()
  // For tests and for debugging in the console.
  window.mytasks = { tasks }
}

const howMany = (n) => `${n} task${n === 1 ? '' : 's'}`

startApp({ app: 'mytasks', open: openTasks, signIn: showSignIn })
