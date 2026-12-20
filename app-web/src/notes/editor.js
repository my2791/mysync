import { autocompletion, completionKeymap, startCompletion } from '@codemirror/autocomplete'
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands'
import { markdown } from '@codemirror/lang-markdown'
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language'
import { searchKeymap, highlightSelectionMatches, search, openSearchPanel, closeSearchPanel, searchPanelOpen } from '@codemirror/search'
import { Annotation, Compartment, EditorState, Facet, StateEffect, StateField } from '@codemirror/state'
import { Decoration, EditorView, MatchDecorator, ViewPlugin, WidgetType, drawSelection, keymap, placeholder } from '@codemirror/view'
import { tags } from '@lezer/highlight'
import { table_layout, table_row, table_skeleton } from '../core/mysync_core.js'
import { pictureMarkdown, pictureTypes } from './images.js'

const fromOutside = Annotation.define()

const highlight = HighlightStyle.define([
  { tag: tags.heading1, fontSize: '1.5em', fontWeight: '700' },
  { tag: tags.heading2, fontSize: '1.3em', fontWeight: '700' },
  { tag: [tags.heading3, tags.heading4, tags.heading5, tags.heading6], fontSize: '1.1em', fontWeight: '700' },
  { tag: tags.strong, fontWeight: '700' },
  { tag: tags.emphasis, fontStyle: 'italic' },
  { tag: tags.strikethrough, textDecoration: 'line-through' },
  { tag: [tags.link, tags.url], color: 'var(--accent)' },
  { tag: tags.monospace, fontFamily: 'var(--mono)', fontSize: '0.92em' },
  { tag: [tags.processingInstruction, tags.meta, tags.quote], color: 'var(--muted)' },
])

// A link to another note is that note's id in double square brackets. The
// text keeps the id, so the link survives a rename; the editor shows the
// note's current title in its place.
const LINK = /\[\[([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\]\]/g
const titlesChanged = StateEffect.define()

class LinkWidget extends WidgetType {
  constructor(id, title) {
    super()
    this.id = id
    this.title = title
  }
  eq(other) {
    return other.id === this.id && other.title === this.title
  }
  toDOM() {
    const link = document.createElement('span')
    link.className = this.title == null ? 'cm-notelink missing' : 'cm-notelink'
    link.dataset.noteLink = this.id
    link.textContent = this.title ?? 'deleted note'
    link.title = this.title == null ? 'The note this pointed to no longer exists' : 'Open this note'
    return link
  }
  ignoreEvent() {
    return false
  }
}

// A picture is a Markdown image whose address is the id of a file in
// Myfiles. The text keeps that; the editor shows the picture in its place.
// Its name holds no square bracket (images.js writes none): a "![" typed
// earlier on the line is no part of the picture that follows it.
const IMAGE = /!\[([^\[\]\n]*)\]\(mysync-file:([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\)/g

class ImageWidget extends WidgetType {
  constructor(id, alt, images) {
    super()
    this.id = id
    this.alt = alt
    this.images = images
    this.about = images.about(id)
  }
  eq(other) {
    return other.id === this.id && other.alt === this.alt && other.about?.version === this.about?.version
  }
  toDOM(view) {
    const box = document.createElement('span')
    box.className = 'cm-image'
    const say = (text) => {
      box.classList.add('missing')
      box.textContent = text
    }
    if (!this.about) {
      say(this.alt ? `${this.alt} (picture not found)` : 'picture not found')
      box.title = 'The picture this pointed to is no longer among your files'
      return box
    }
    const { name, size } = this.about
    const picture = document.createElement('img')
    picture.alt = this.alt || name
    picture.title = name
    picture.draggable = false
    // A picture seen before keeps its room, so the text below does not jump.
    if (size) Object.assign(picture, size)
    picture.onload = () => {
      this.images.measured(this.id, picture.naturalWidth, picture.naturalHeight)
      view.requestMeasure()
    }
    picture.onerror = () => say(`${name} (cannot be shown)`)
    box.textContent = `${name}…`
    box.classList.add('waiting')
    this.images.load(this.id).then(
      (url) => {
        picture.src = url
        box.classList.remove('waiting')
        box.replaceChildren(picture)
      },
      (error) => {
        box.classList.remove('waiting')
        say(`${name} (${error.message})`)
        box.title = 'It is tried again the next time the note syncs or is opened'
        view.requestMeasure()
      },
    )
    return box
  }
  ignoreEvent() {
    return false
  }
}

// A picture on its way to the server: a mark where it will go, which moves
// with the text around it and stays before what is typed at its place, so
// that the picture lands where it was asked for. Opening another note
// leaves the marks behind.
const uploadStarted = StateEffect.define({ map: (value, changes) => ({ ...value, at: changes.mapPos(value.at, -1) }) })
const uploadEnded = StateEffect.define()

class UploadWidget extends WidgetType {
  constructor(name) {
    super()
    this.name = name
  }
  eq(other) {
    return other.name === this.name
  }
  toDOM() {
    const mark = document.createElement('span')
    mark.className = 'cm-image waiting'
    mark.textContent = `Adding ${this.name}…`
    return mark
  }
}

const uploads = StateField.define({
  create: () => Decoration.none,
  update(marks, transaction) {
    marks = marks.map(transaction.changes)
    for (const effect of transaction.effects) {
      if (effect.is(uploadStarted)) {
        const { key, name, at } = effect.value
        // A `side` below zero keeps it before what is typed there, and
        // several at one place in the order they were given.
        marks = marks.update({ add: [Decoration.widget({ widget: new UploadWidget(name), side: Math.min(-1, key - 10000), key, name }).range(at)] })
      } else if (effect.is(uploadEnded)) {
        marks = marks.update({ filter: (_from, _to, mark) => mark.spec.key !== effect.value })
      }
    }
    return marks
  },
  provide: (field) => EditorView.decorations.from(field),
})

/** Where the mark of an upload is now, or null when its note is no longer the one open. */
function uploadAt(state, key) {
  let at = null
  state.field(uploads, false)?.between(0, state.doc.length, (from, _to, mark) => {
    if (mark.spec.key === key) at = from
  })
  return at
}

/** How "/" asks for a picture: the editor that knows where pictures are kept says how. */
const choosePicture = Facet.define({ combine: (values) => values[0] ?? null })

// What typing "/" offers. `prefix` commands mark the whole line; the others
// insert `before` and `after` around the cursor (or around `sample`, selected
// so that typing replaces it).
const SLASH_COMMANDS = [
  { label: 'Heading 1', detail: '#', prefix: '# ' },
  { label: 'Heading 2', detail: '##', prefix: '## ' },
  { label: 'Heading 3', detail: '###', prefix: '### ' },
  { label: 'Bold', detail: '**text**', before: '**', after: '**' },
  { label: 'Italic', detail: '*text*', before: '*', after: '*' },
  { label: 'Strikethrough', detail: '~~text~~', before: '~~', after: '~~' },
  { label: 'Bullet list', detail: '-', prefix: '- ' },
  { label: 'Numbered list', detail: '1.', prefix: '1. ' },
  { label: 'Checklist', detail: '- [ ]', prefix: '- [ ] ' },
  { label: 'Quote', detail: '>', prefix: '> ' },
  { label: 'Link to a note', detail: '[[', noteLink: true },
  { label: 'Web link', detail: '[text](url)', before: '[', sample: 'text', after: '](https://)' },
  { label: 'Picture', detail: '![]()', picture: true },
  { label: 'Code', detail: '`code`', before: '`', after: '`' },
  { label: 'Code block', detail: '```', before: '```\n', after: '\n```' },
  { label: 'Divider', detail: '---', before: '---\n', after: '' },
  { label: 'Table', detail: '| a | b |', table: true },
]

function runSlashCommand(command) {
  return (view, _completion, from, to) => {
    // `from` is just after the slash: the slash and what was typed after it go.
    const start = from - 1
    if (command.noteLink) {
      view.dispatch({ changes: { from: start, to, insert: '[[' }, selection: { anchor: start + 2 } })
      setTimeout(() => startCompletion(view))
    } else if (command.picture) {
      view.dispatch({ changes: { from: start, to }, selection: { anchor: start } })
      view.state.facet(choosePicture)?.(view)
    } else if (command.table) {
      // A table starts on a line of its own; the cursor goes to its first cell.
      const lead = start > view.state.doc.lineAt(start).from ? '\n' : ''
      view.dispatch({ changes: { from: start, to, insert: lead + table_skeleton(2) }, selection: { anchor: start + lead.length + 2 } })
    } else if (command.prefix) {
      const line = view.state.doc.lineAt(start)
      // Replace a heading, list or quote marker the line already has.
      const existing = /^(#{1,6} |[-*+] \[[ xX]\] |[-*+] |\d+\. |> )/.exec(line.text)?.[0] ?? ''
      const prefixEnd = Math.min(line.from + existing.length, start)
      view.dispatch({
        changes: [{ from: line.from, to: prefixEnd, insert: command.prefix }, { from: start, to }],
        selection: { anchor: start + command.prefix.length - (prefixEnd - line.from) },
      })
    } else {
      const sample = command.sample ?? ''
      const anchor = start + command.before.length
      view.dispatch({
        changes: { from: start, to, insert: command.before + sample + command.after },
        selection: { anchor, head: anchor + sample.length },
      })
    }
  }
}

// Tables stay the Markdown they are; the editor only makes them readable.
// Their lines are set in a fixed-width type, and each cell is followed by as
// much empty room as its column needs to line up. None of that is text: the
// note is not changed by looking at it. Where the tables and their cells are
// is the core's business (tables.rs).
class PadWidget extends WidgetType {
  constructor(width) {
    super()
    this.width = width
  }
  eq(other) {
    return other.width === this.width
  }
  toDOM() {
    const pad = document.createElement('span')
    pad.className = 'cm-table-pad'
    pad.style.width = `${this.width}ch`
    return pad
  }
}

const TABLE_LINES = ['cm-table cm-table-head', 'cm-table cm-table-rule', 'cm-table']

function readTables(state) {
  const tables = JSON.parse(table_layout(state.doc.toString()))
  const marks = []
  for (const table of tables) {
    table.rows.forEach((cells, row) => {
      const line = state.doc.line(table.line + row + 1)
      marks.push(Decoration.line({ class: TABLE_LINES[Math.min(row, 2)] }).range(line.from))
      const pipe = (at) => line.text[at] === '|' && marks.push(Decoration.mark({ class: 'cm-table-pipe' }).range(line.from + at, line.from + at + 1))
      if (cells.length) pipe(cells[0].from - 1)
      for (const cell of cells) {
        pipe(cell.to)
        if (cell.pad) marks.push(Decoration.widget({ widget: new PadWidget(cell.pad), side: -1 }).range(line.from + cell.to))
      }
    })
  }
  return { tables, decorations: Decoration.set(marks, true) }
}

const tableField = StateField.define({
  create: readTables,
  update: (value, transaction) => (transaction.docChanged ? readTables(transaction.state) : value),
  provide: (field) => EditorView.decorations.from(field, (value) => value.decorations),
})

/** The table the cursor is in: `{ table, row, cells, line }`, or null. */
function tableAt(state) {
  const line = state.doc.lineAt(state.selection.main.head)
  for (const table of state.field(tableField).tables) {
    const row = line.number - 1 - table.line
    if (row >= 0 && row < table.rows.length) return { table, row, cells: table.rows[row], line }
  }
  return null
}

/** Tab goes to the next cell, and past the last one starts a new row; Shift-Tab goes back. */
function moveCell(step) {
  return (view) => {
    const here = tableAt(view.state)
    if (!here || !view.state.selection.main.empty) return false
    const { table, line } = here
    const offset = view.state.selection.main.head - line.from
    let row = here.row
    let cell = here.cells.findIndex((each) => offset <= each.to)
    if (cell < 0) cell = here.cells.length - 1
    cell += step
    // Off the end of a row: on to the next one, over the line of dashes.
    while (cell < 0 || cell >= table.rows[row].length) {
      row += step
      if (row === 1) row += step
      if (row < 0) return true
      if (row >= table.rows.length) {
        const last = view.state.doc.line(table.line + table.rows.length)
        view.dispatch({ changes: { from: last.to, insert: `\n${table_row(table.rows[0].length)}` }, selection: { anchor: last.to + 3 }, scrollIntoView: true })
        return true
      }
      cell = step > 0 ? 0 : table.rows[row].length - 1
    }
    const target = view.state.doc.line(table.line + row + 1)
    view.dispatch({ selection: { anchor: target.from + table.rows[row][cell].text_to }, scrollIntoView: true })
    return true
  }
}

/**
 * Enter in a table starts a new row below rather than breaking the row in
 * two. In a last row that is still empty it ends the table instead.
 */
function newTableRow(view) {
  const here = tableAt(view.state)
  const { main } = view.state.selection
  if (!here || !main.empty || main.head === here.line.from) return false
  const { table, row, cells, line } = here
  const blank = cells.every((cell) => cell.text_from === cell.text_to)
  if (blank && row > 1 && row === table.rows.length - 1) {
    view.dispatch({ changes: { from: line.from, to: line.to }, selection: { anchor: line.from } })
    return true
  }
  // Under the heading, the new row goes below the line of dashes.
  const after = view.state.doc.line(table.line + Math.max(row, 1) + 1)
  view.dispatch({ changes: { from: after.to, insert: `\n${table_row(table.rows[0].length)}` }, selection: { anchor: after.to + 3 }, scrollIntoView: true })
  return true
}

const tableKeymap = [
  { key: 'Tab', run: moveCell(1), shift: moveCell(-1) },
  { key: 'Enter', run: newTableRow },
]

/** After a "/" at the start of a line or after a space, offer the formatting commands. */
function completeSlash(context) {
  const before = context.matchBefore(/\/[\w ]*/)
  if (!before) return null
  const previous = context.state.sliceDoc(before.from - 1, before.from)
  if (previous && !/\s/.test(previous)) return null
  return {
    from: before.from + 1,
    options: SLASH_COMMANDS.filter((command) => !command.picture || context.state.facet(choosePicture)).map((command, i) => ({ label: command.label, detail: command.detail, boost: -i, apply: runSlashCommand(command) })),
    validFor: /^[\w ]*$/,
  }
}

/**
 * A Markdown editor in `parent`.
 * `onChange` fires when the user edits. `links` connects it to the other notes:
 *   links.targets()   the notes that can be linked: [{ id, title, detail }]
 *   links.title(id)   a note's current title, or null if it is gone
 *   links.create(t)   makes a note titled t and returns its id
 *   links.open(id)    called when a link is clicked
 * `images` keeps the pictures (images.js); `images.failed(message)` is told
 * when one could not be added, and `images.missed(message)` when one did not
 * get into the text because the note was closed meanwhile.
 */
export function createEditor(parent, { onChange, links, images }) {
  const linkDecorator = new MatchDecorator({
    regexp: LINK,
    decoration: (match) => Decoration.replace({ widget: new LinkWidget(match[1], links.title(match[1])) }),
  })
  const noteLinks = ViewPlugin.fromClass(
    class {
      constructor(view) {
        this.decorations = linkDecorator.createDeco(view)
      }
      update(update) {
        const renamed = update.transactions.some((t) => t.effects.some((e) => e.is(titlesChanged)))
        this.decorations = renamed ? linkDecorator.createDeco(update.view) : linkDecorator.updateDeco(update, this.decorations)
      }
    },
    {
      decorations: (plugin) => plugin.decorations,
      // The cursor steps over a link as one character; Backspace removes it whole.
      provide: (plugin) => EditorView.atomicRanges.of((view) => view.plugin(plugin)?.decorations || Decoration.none),
    },
  )

  const imageDecorator = new MatchDecorator({
    regexp: IMAGE,
    decoration: (match) => Decoration.replace({ widget: new ImageWidget(match[2], match[1], images) }),
  })
  const noteImages = ViewPlugin.fromClass(
    class {
      constructor(view) {
        this.decorations = imageDecorator.createDeco(view)
      }
      update(update) {
        const refreshed = update.transactions.some((t) => t.effects.some((e) => e.is(titlesChanged)))
        this.decorations = refreshed ? imageDecorator.createDeco(update.view) : imageDecorator.updateDeco(update, this.decorations)
      }
    },
    {
      decorations: (plugin) => plugin.decorations,
      provide: (plugin) => EditorView.atomicRanges.of((view) => view.plugin(plugin)?.decorations || Decoration.none),
    },
  )

  // Pictures go to the server one after the other, in the order they were
  // given, each on a line of its own after the first.
  let uploadCount = 0
  let uploading = Promise.resolve()
  // What became of the pictures that did not get into the text because
  // their place was gone: said together, so that a later one does not take
  // the place of an earlier one before it was read.
  let missed = []
  const miss = (line) => {
    missed.push(line)
    images.missed(missed.join(' '))
  }
  function addPictures(view, pictures, at) {
    if (pictures.length) missed = []
    pictures.forEach((picture, index) => {
      const key = ++uploadCount
      const called = `“${picture.name || 'picture'}”`
      view.dispatch({ effects: uploadStarted.of({ key, name: picture.name || 'picture', at }) })
      uploading = uploading.then(async () => {
        // The note was left before this picture's turn came: it is not sent, and that is said.
        if (uploadAt(view.state, key) == null) {
          miss(`${called} was not sent: the note was closed, or its place deleted, before its turn came.`)
          return
        }
        let text = ''
        try {
          const { id, name } = await images.add(picture)
          text = (index ? '\n' : '') + pictureMarkdown(id, name)
        } catch (error) {
          images.failed(error.message)
        }
        const from = uploadAt(view.state, key)
        if (from == null) {
          // The file is there all the same: said, so that it is not a surprise in Files.
          if (text) miss(`${called} is in Files, attached to the note, but not in its text: the note was closed, or its place deleted, meanwhile.`)
          return
        }
        const { main } = view.state.selection
        // The marks stay before what goes in at their place. Those given
        // later for this place go after this picture, not before it.
        const later = []
        view.state.field(uploads).between(from, from, (_from, _to, mark) => {
          if (mark.spec.key > key) later.push(mark.spec)
        })
        view.dispatch({
          changes: text ? { from, insert: text } : undefined,
          selection: text && main.empty && main.head === from ? { anchor: from + text.length } : undefined,
          effects: [uploadEnded.of(key), ...later.flatMap((mark) => [uploadEnded.of(mark.key), uploadStarted.of({ key: mark.key, name: mark.name, at: from + text.length })])],
        })
      })
    })
  }
  // The pictures in what was pasted or dropped: those a note can show, and
  // how many it cannot (an SVG, a HEIC). Those are refused here and said:
  // left to the editor, a paste of one would go in as no text at all, over
  // what is selected, and a drop of an SVG as its source.
  const picturesIn = (transfer) => {
    const all = [...(transfer?.files || [])].filter((file) => /^image\//.test(file.type) || /\.hei[cf]$/i.test(file.name))
    const pictures = all.filter((file) => images.accepts(file))
    return { pictures, refused: all.length - pictures.length }
  }
  const refuse = () => images.failed('Only JPEG, PNG, GIF, WebP and AVIF pictures can be shown in a note.')
  const chooser = Object.assign(document.createElement('input'), { type: 'file', accept: pictureTypes, multiple: true, hidden: true })
  chooser.setAttribute('aria-label', 'Add a picture')
  chooser.onchange = () => {
    const pictures = [...chooser.files].filter((file) => images.accepts(file))
    if (pictures.length < chooser.files.length) refuse()
    chooser.value = ''
    addPictures(view, pictures, view.state.selection.main.head)
    view.focus()
  }
  if (images) parent.append(chooser)

  // After "[[", offer the other notes by title; choosing one inserts its id.
  const completeLink = (context) => {
    const before = context.matchBefore(/\[\[[^\[\]\n]*/)
    if (!before) return null
    const typed = before.text.slice(2).trim()
    const insert = (id) => (view, _completion, from, to) => {
      const closed = view.state.sliceDoc(to, to + 2) === ']]'
      view.dispatch({ changes: { from, to: closed ? to + 2 : to, insert: `${id}]]` }, selection: { anchor: from + id.length + 2 } })
    }
    const targets = links.targets()
    const options = targets.map(({ id, title, detail }) => ({ label: title, detail, apply: insert(id) }))
    if (typed && !targets.some(({ title }) => title.toLowerCase() === typed.toLowerCase())) {
      // Labelled so that it never outranks an existing note that matches what was typed.
      options.push({ label: `New note “${typed}”`, boost: -99, apply: (...args) => insert(links.create(typed))(...args) })
    }
    return { from: before.from + 2, options, validFor: /^[^\[\]\n]*$/ }
  }
  // Whether the browser checks spelling and corrects while typing.
  let assist = true
  const typing = new Compartment()
  const typingAttributes = () =>
    EditorView.contentAttributes.of({
      'aria-label': 'Note',
      spellcheck: String(assist),
      autocorrect: assist ? 'on' : 'off',
      autocapitalize: assist ? 'sentences' : 'off',
    })
  const extensions = () => [
    history(),
    drawSelection(),
    EditorView.lineWrapping,
    markdown(),
    syntaxHighlighting(highlight),
    search({ top: true }),
    EditorState.phrases.of({
      next: 'Next', previous: 'Previous', all: 'All', replace: 'Replace', 'replace all': 'Replace all',
      'match case': 'Match case', regexp: 'Regex', 'by word': 'Whole word',
    }),
    highlightSelectionMatches(),
    placeholder('Write something, or type / for formatting…'),
    noteLinks,
    ...(images ? [noteImages, uploads, choosePicture.of(() => chooser.click())] : []),
    tableField,
    autocompletion({ override: [completeLink, completeSlash], icons: false }),
    EditorView.domEventHandlers({
      click(event) {
        const link = event.target.closest?.('[data-note-link]')
        if (!link || event.altKey) return false
        event.preventDefault()
        links.open(link.dataset.noteLink)
        return true
      },
      // A copied picture or screenshot. Text that comes with a picture of
      // itself, as from a spreadsheet, is pasted as the text it is.
      paste(event, view) {
        if (!images || event.clipboardData?.getData('text/plain')) return false
        const { pictures, refused } = picturesIn(event.clipboardData)
        if (!pictures.length && !refused) return false
        event.preventDefault()
        if (refused) refuse()
        addPictures(view, pictures, view.state.selection.main.to)
        return true
      },
      drop(event, view) {
        const { pictures, refused } = images ? picturesIn(event.dataTransfer) : { pictures: [], refused: 0 }
        if (!pictures.length && !refused) return false
        event.preventDefault()
        if (refused) refuse()
        addPictures(view, pictures, view.posAtCoords({ x: event.clientX, y: event.clientY }) ?? view.state.selection.main.head)
        view.focus()
        return true
      },
    }),
    keymap.of([...completionKeymap, ...tableKeymap, ...defaultKeymap, ...historyKeymap, ...searchKeymap, indentWithTab]),
    typing.of(typingAttributes()),
    EditorView.updateListener.of((update) => {
      if (update.docChanged && !update.transactions.some((t) => t.annotation(fromOutside))) onChange()
    }),
  ]
  const view = new EditorView({ parent, state: EditorState.create({ doc: '', extensions: extensions() }) })

  return {
    text: () => view.state.doc.toString(),
    focus: () => view.focus(),
    /** Opens the search within the note, or closes it when it is open. */
    toggleSearch() {
      if (searchPanelOpen(view.state)) { closeSearchPanel(view); view.focus() } else openSearchPanel(view)
    },
    /** Titles of other notes, or the pictures, may have changed: redraw the links and the pictures. */
    refreshLinks() {
      view.dispatch({ effects: titlesChanged.of(null) })
    },
    setTypingAssistance(on) {
      if (assist === on) return
      assist = on
      view.dispatch({ effects: typing.reconfigure(typingAttributes()) })
    },
    /** Opens another note: replaces everything and forgets the undo history. */
    open(text) {
      view.setState(EditorState.create({ doc: text, extensions: extensions() }))
    },
    /**
     * Brings in a change made elsewhere. Only the part that differs is
     * replaced, so the cursor and the scroll position stay where they are.
     */
    merge(text) {
      const current = view.state.doc.toString()
      if (current === text) return
      let start = 0
      const limit = Math.min(current.length, text.length)
      while (start < limit && current[start] === text[start]) start++
      let endCurrent = current.length
      let endText = text.length
      while (endCurrent > start && endText > start && current[endCurrent - 1] === text[endText - 1]) {
        endCurrent--
        endText--
      }
      view.dispatch({
        changes: { from: start, to: endCurrent, insert: text.slice(start, endText) },
        annotations: fromOutside.of(true),
      })
    },
  }
}
