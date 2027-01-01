import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { h } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { createQueryBuilder } from '../query.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { loadBookOrders, saveBookOrders, saveSession, setUnsent } from '../storage.js'
import { claimTab, releaseTab } from '../tab.js'
import { dayText, today } from '../tasks/tasks.js'
import { updateNotice } from '../update.js'
import { Books, SHELVES, SORTS, bookQueryDepth, coverOf, coverUrl, describeBookQuery, readBooks } from './books.js'

function showSignIn(last, notice = '') {
  show(signInForm({
    here: 'books',
    title: 'mybooks',
    intro: 'Your books, kept in your mysync account. Sign in with the same server, username and password as for your notes.',
    last,
    notice,
    async enter(server, username, password, code) {
      const session = await signIn(server, username, password, code)
      saveSession(session)
      await openBooks(session)
    },
  }))
}

const shelfName = (shelf) => SHELVES.find(([id]) => id === shelf)?.[1] || 'All books'
/** A rating as text, where no half star can be drawn: "★★★½". */
const starsText = (rating) => '★'.repeat(Math.floor(rating)) + (rating % 1 ? '½' : '')
/** A rating drawn: the full stars, half a one where there is a half, and the rest empty. */
const starsOf = (rating) =>
  h('span.stars', { role: 'img', 'aria-label': `${rating} of 5 stars` },
    '★'.repeat(Math.floor(rating)), rating % 1 > 0 && h('span.half', {}, '☆'), '☆'.repeat(5 - Math.ceil(rating)))
/** "3.4 MB", "640 KB". */
const weight = (bytes) => (bytes >= 1024 * 1024 ? `${(bytes / 1024 / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`)
/** What a photo is called as a file: the end of its name says what kind it is. */
const photoEnding = (mime) => ({ 'image/jpeg': 'jpg' })[mime] || mime.split('/')[1] || 'jpg'
const howMany = (n, one = 'book', many = `${one}s`) => `${n} ${n === 1 ? one : many}`
/** A day as a sentence has it: "today", "yesterday", "Tue 31 Mar". */
const dayWords = (day) => {
  const text = dayText(day, today())
  return /^(Today|Tomorrow|Yesterday)$/.test(text) ? text.toLowerCase() : text
}
/** "Page 120 of 500 (24%)", as far as it is known. */
function progress(book) {
  if (!book.page) return ''
  if (!book.pages) return `Page ${book.page}`
  return `Page ${book.page} of ${book.pages} (${Math.min(100, Math.round((book.page / book.pages) * 100))}%)`
}
/** One reading in words. */
function readingText(reading) {
  if (!reading.done) return reading.start ? `Reading since ${dayWords(reading.start)}` : 'Reading'
  if (reading.start && reading.finish) return `${dayText(reading.start, today())} – ${dayText(reading.finish, today())}`
  if (reading.finish) return `Finished ${dayWords(reading.finish)}`
  return reading.start ? `Started ${dayWords(reading.start)}, finished some day` : 'Read, some day'
}
const splitNames = (text) => text.split(/[,;\n]/).map((name) => name.trim()).filter(Boolean)
const splitTags = (text) => text.split(/[\s,]+/).filter(Boolean)
/** Genres have commas between them and nothing else, here as on the phone: "History; politics" is one. */
const splitGenres = (text) => text.split(',').map((name) => name.trim()).filter(Boolean)
/** What a form of a book holds, as the core names each and as a sentence does. */
const BOOK_FIELDS = [
  ['title', 'the title'], ['authors', 'the authors'], ['publisher', 'the publisher'], ['year', 'the year'], ['pages', 'the pages'], ['isbn', 'the ISBN'],
  ['language', 'the language'], ['genres', 'the genres'], ['tags', 'the tags'], ['rating', 'the rating'], ['notes', 'the notes'],
]
const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null)
/** What to say when a form and another device changed the same things; `what` names them. */
const changedElsewhere = (what) =>
  `Changed on another device while this form was open: ${what.join(', ')}. Save again to keep what is here, or close the form to keep what is there.`

/** What a line of a search can look at, as the core names it and as the screen does. */
const FIELDS = [
  ['any', 'Anywhere'], ['title', 'Title'], ['author', 'Author'], ['genre', 'Genre'], ['tag', 'Tag'], ['shelf', 'Shelf'], ['language', 'Language'],
  ['publisher', 'Publisher'], ['notes', 'Notes'], ['year', 'Year'], ['pages', 'Pages'], ['rating', 'Stars'], ['timesread', 'Times read'],
]
/** The fields that compare a number, each with what the number is. */
const COUNTS = { year: 'Year', pages: 'Number of pages', rating: 'Number of stars', timesread: 'Number of times read' }
const AS_SHELVED = { sort: 'shelf', descending: false }

async function openBooks(session) {
  const { records, model: books } = await openStored(Books, session, 'mybooks', 'books')

  /**
   * What the pane lists: a shelf (`{ shelf }`, '' being all books), a tag
   * (`{ tag }`), a genre (`{ genre }`), a saved search (`{ saved }`, its
   * id), 'search' (one that is being put together), 'quotes' or 'bin'.
   */
  let view = { shelf: 'reading' }
  /** While the search of the saved view that is listed is being changed: the view as the form found it. */
  let changing = null
  /** The order each list was last put in, by `place()`; a saved view keeps its own. */
  let orders = loadBookOrders()
  /** The order of a search that is not saved yet. */
  let searchOrder = AS_SHELVED
  /** The id of the book the pane shows in place of the list, if one is open. */
  let openId = null
  /** Choosing several books: whether that is going on, which are chosen, and the one chosen last. */
  let selecting = false
  const picked = new Set()
  let lastPicked = null
  /** The ids of the books that are listed, in their order. */
  let listedIds = []
  /** While a book is being written: `{ changed, close }`. */
  let editing = null
  /** How many photos are on their way to the server: they are lost if the page is left. */
  let sending = 0
  /** While a photo is looked at: `{ refresh, close }`. */
  let viewer = null
  /** The settings while they are open: `{ dialog, refresh }`. */
  let settingsShown = null
  books.hasDraft = () => (editing?.changed?.() ?? false) || !!quoteText.value.trim() || sending > 0
  /** The day the screen was last drawn for; it is drawn again when the day turns. */
  let drawnOn = today()
  // A book that is being typed and not yet saved counts as unsent too, so
  // that signing out elsewhere on the site warns about it.
  const tellUnsent = () => setUnsent('mybooks', books.unsent + (books.hasDraft() ? 1 : 0))

  const status = statusButton(books)
  const views = h('ul.views')
  const toast = h('div.toast.hidden', { role: 'status' })
  const heading = h('h2')
  const upButton = h('button.up', { type: 'button', onclick: () => closeBook() })
  const addButton = h('button.primary', { type: 'button', onclick: () => addBook() }, 'Add a book')
  const editButton = h('button', { type: 'button', onclick: () => edit(openId) }, 'Edit')
  const deleteButton = h('button.danger', { type: 'button', onclick: () => trash(openId) }, 'Delete')
  const emptyBinButton = h('button.danger', { type: 'button', onclick: () => emptyBin() }, 'Empty bin')
  const find = h('input.find', { type: 'search', name: 'find', placeholder: 'Search', 'aria-label': 'Search', autocomplete: 'off', oninput: () => renderList() })
  const sortSelect = h('select', { name: 'sort', 'aria-label': 'Order', onchange: () => setOrder({ ...order(), sort: sortSelect.value }) },
    SORTS.map(([sort, name]) => h('option', { value: sort }, name)))
  const sortWay = h('button.way', { type: 'button', onclick: () => setOrder({ ...order(), descending: !order().descending }) })
  const tools = h('div.tools', {}, find, sortSelect, sortWay)
  const items = h('ul.books')
  // Over the books of a list: how many there are, and the way to choose several and delete them together.
  const listCount = h('span')
  const pickCount = h('strong', { role: 'status' })
  const selectButton = h('button.link', { type: 'button', onclick: () => startSelecting() }, 'Select')
  const pickAllButton = h('button.link', { type: 'button', onclick: () => pickAll() })
  const deletePickedButton = h('button.danger', { type: 'button', onclick: () => trashPicked() }, 'Delete selected')
  const doneButton = h('button.link', { type: 'button', onclick: () => { stopSelecting(); selectButton.focus() } }, 'Done')
  const selectBar = h('div.selectbar', {}, listCount, pickCount, pickAllButton, h('span.spacer'), deletePickedButton, selectButton, doneButton)

  // The search: the same form as the notes have, over what a book has.
  const builder = createQueryBuilder({
    fields: FIELDS,
    counts: COUNTS,
    halves: ['rating'],
    choices: {
      genre: { label: 'Genre', choose: 'Choose a genre…', none: 'No genres yet', options: () => books.genres().map(({ genre }) => [genre, genre]) },
      tag: { label: 'Tag', choose: 'Choose a tag…', none: 'No tags yet', options: () => books.tags().map(({ tag }) => [tag, `#${tag}`]) },
      shelf: { label: 'Shelf', choose: 'Choose a shelf…', none: 'No shelves', options: () => SHELVES },
    },
    things: 'books',
    depth: bookQueryDepth(),
    onChange: () => { renderSearch(); renderList() },
  })
  const searchTitle = h('strong')
  const searchWords = h('p.hint.words')
  const viewNameInput = h('input', { type: 'text', name: 'view', placeholder: 'Name of the view', 'aria-label': 'Name of the view', autocomplete: 'off', maxlength: '60', oninput: () => renderSearch(), onkeydown: (event) => { if (event.key === 'Enter') saveView() } })
  const saveViewButton = h('button.primary', { type: 'button', onclick: () => saveView() }, 'Save as view')
  const deleteViewButton = h('button.danger', { type: 'button', onclick: () => deleteView() }, 'Delete view')
  const searchMessage = h('p.message', { role: 'status' })
  const searchBox = h('section.searchbox', { 'aria-label': 'Search' },
    h('div.searchbox-head', {}, searchTitle, h('span.spacer'), h('button.q-remove', { type: 'button', 'aria-label': 'Close the search', title: 'Close the search', onclick: () => closeSearch() }, '×')),
    builder.element,
    searchWords,
    h('div.searchbox-save', {}, viewNameInput, saveViewButton),
    searchMessage,
    deleteViewButton,
  )
  // A saved view says what it looks for, with the way to change that.
  const savedWords = h('span.words')
  const savedLine = h('p.saved', {}, savedWords, h('button.link', { type: 'button', onclick: () => changeView() }, 'Edit search'))

  // The open book. What can be typed in stays in place while the rest is
  // drawn again, so that a sync does not take the words from under the keys.
  const info = h('div.info')
  const pageInput = h('input', { type: 'number', name: 'page', min: '0', max: '99999', inputmode: 'numeric', 'aria-label': 'Page read to' })
  const pageOf = h('span.hint')
  const pageMessage = h('p.message', { role: 'status' })
  const pageForm = h('form.page', { onsubmit: (event) => { event.preventDefault(); setPage() } },
    h('label', {}, 'Page', pageInput), pageOf, h('button', { type: 'submit' }, 'Save page'))
  const more = h('div.more')
  // The photos kept with the book: small ones in a grid, each opening the photo itself.
  const photoGrid = h('ul.photos')
  const photoMessage = h('p.message', { role: 'status' })
  const photoPicker = h('input', { type: 'file', name: 'photos', accept: 'image/*', multiple: true, hidden: true, 'aria-label': 'Photos to add', onchange: () => {
    const files = [...photoPicker.files]
    photoPicker.value = ''
    if (files.length) addPhotos(files)
  } })
  const photoBar = h('div.photobar', {}, h('button', { type: 'button', onclick: () => photoPicker.click() }, 'Add photos…'), photoPicker, photoMessage)
  const quoteList = h('ul.quotes')
  const quoteText = h('textarea', { name: 'quote', rows: '3', placeholder: 'A passage worth keeping', 'aria-label': 'Add a quote' })
  const quotePage = h('input', { type: 'text', name: 'where', placeholder: 'Page', 'aria-label': 'Page of the quote', maxlength: '20', autocomplete: 'off' })
  const quoteMessage = h('p.message', { role: 'status' })
  const quoteForm = h('form.quote', { oninput: () => tellUnsent(), onsubmit: (event) => { event.preventDefault(); addQuote() } },
    quoteText, h('div.row', {}, quotePage, h('span.spacer'), h('button.primary', { type: 'submit' }, 'Add quote')), quoteMessage)
  const detail = h('div.book', {}, info, pageForm, pageMessage, more, h('h3', {}, 'Photos'), photoGrid, photoBar, h('h3', {}, 'Quotes'), quoteList, quoteForm)

  const pane = h('main.pane', {},
    h('header.bar', {},
      h('button.back', { type: 'button', 'aria-label': 'Back to the shelves', onclick: () => { shell.dataset.open = 'list' } }, '‹ Shelves'),
      upButton,
      heading,
      h('span.spacer'),
      addButton,
      editButton,
      deleteButton,
      emptyBinButton,
    ),
    h('div.sheet', {}, searchBox, savedLine, tools, selectBar, items, detail),
  )
  const shell = h('div.shell', { 'data-open': 'note' },
    h('aside.sidebar', {},
      updateNotice('mybooks', async () => { editing?.close(); await books.writes }),
      views,
      appMenu('books'),
      h('footer.bar', {}, status, h('span.spacer'), h('button.link', { type: 'button', onclick: () => showSettings() }, 'Settings')),
    ),
    pane,
    toast,
  )

  const sameView = (a, b) => JSON.stringify(a) === JSON.stringify(b)
  /** The saved view that is listed, if one is. */
  const savedView = () => (view?.saved ? books.views().find(({ id }) => id === view.saved) : null)
  /** Whether the pane shows the form a search is put together in. */
  const searching = () => view === 'search' || !!changing
  const viewName = () =>
    view === 'quotes' ? 'Quotes'
      : view === 'photos' ? 'Photos'
      : view === 'bin' ? 'Bin'
      : view === 'search' ? 'Search'
      : 'tag' in view ? `#${view.tag}`
      : 'genre' in view ? view.genre
      : 'saved' in view ? savedView()?.name || 'View'
      : shelfName(view.shelf)

  /** What the order of the listed books is remembered under. */
  const place = () => ('tag' in view ? 'tag' : 'genre' in view ? 'genre' : view.shelf || 'all')
  /** The order the listed books are in: `{ sort, descending }`. */
  function order() {
    if (view === 'search') return searchOrder
    if (view?.saved) {
      const saved = savedView()
      return saved ? { sort: saved.sort, descending: saved.descending } : AS_SHELVED
    }
    return orders[place()] || AS_SHELVED
  }

  /** Puts the listed books in another order. A saved view keeps it with its search, on every device. */
  function setOrder(next) {
    if (view === 'search') searchOrder = next
    else if (view?.saved) {
      // Only the order is said: the view's name and search stay as they are now.
      if (savedView()) attempt(() => books.saveView(view.saved, next))
      return
    } else {
      orders = { ...orders, [place()]: next }
      saveBookOrders(orders)
    }
    renderList()
  }

  function renderViews() {
    const counts = books.counts()
    const entry = (target, name, count) =>
      h('li', { class: sameView(view, target) ? 'selected' : '' },
        h('button', { type: 'button', onclick: () => open(target) }, h('span.name', {}, name), h('span.count', {}, count || '')))
    const tags = books.tags()
    const genres = books.genres()
    const saved = books.views()
    views.replaceChildren(
      h('li.label', {}, 'Default views'),
      ...SHELVES.map(([shelf, name]) => entry({ shelf }, name, counts[shelf])),
      entry({ shelf: '' }, 'All books', counts.want + counts.reading + counts.read),
      h('li.label', {}, 'Explore'),
      entry('quotes', 'Quotes', counts.quotes),
      entry('photos', 'Photos', counts.photos),
      entry('search', 'Search', ''),
      ...(saved.length ? [h('li.label', {}, 'Views')] : []),
      ...saved.map(({ id, name, count }) => entry({ saved: id }, name, count)),
      ...(genres.length ? [h('li.label', {}, 'Genres')] : []),
      ...genres.map(({ genre, count }) => entry({ genre }, genre, count)),
      ...(tags.length ? [h('li.label', {}, 'Tags')] : []),
      ...tags.map(({ tag, count }) => entry({ tag }, `#${tag}`, count)),
      ...(counts.binned ? [entry('bin', 'Bin', counts.binned)] : []),
    )
  }

  /** A book's cover, or its first letter where it has none. */
  function coverOfBook(book) {
    const url = books.cover(book)
    return url
      ? h('img.cover', { src: url, alt: '' })
      : h('span.cover.none', { 'aria-hidden': 'true' }, (book.title.match(/[\p{L}\p{N}]/u)?.[0] || '?').toUpperCase())
  }

  /** One book in a list. `where` says whether to name its shelf. */
  function row(book, { where = false } = {}) {
    const meta = []
    if (where) meta.push(shelfName(book.status))
    if (book.status === 'reading') {
      if (progress(book)) meta.push(progress(book))
      if (book.started) meta.push(`Started ${dayWords(book.started)}`)
    } else if (book.status === 'read') {
      if (book.finished) meta.push(`Finished ${dayWords(book.finished)}`)
      if (book.timesRead > 1) meta.push(`Read ${book.timesRead} times`)
    }
    if (book.quotes) meta.push(howMany(book.quotes, 'quote'))
    if (book.photos) meta.push(howMany(book.photos, 'photo'))
    return h('li', { 'data-id': book.id },
      h('button.what', { type: 'button', onclick: (event) => (selecting ? pick(book.id, event.shiftKey) : openBook(book.id)) },
        coverOfBook(book),
        h('span.text', {},
          h('span.title', {}, book.conflictOf && h('span.badge', {}, 'Conflict copy'), book.title),
          book.authors.length > 0 && h('span.by', {}, book.authors.join(', ')),
          h('span.meta', {}, book.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), meta.join(' · ')),
          book.rating && starsOf(book.rating),
          book.genres.length + book.tags.length > 0 && h('span.tags', {},
            book.genres.map((genre) => h('span.tag.genre', {}, genre)),
            book.tags.map((tag) => h('span.tag', {}, `#${tag}`))),
        ),
      ),
    )
  }

  /** A quote as it stands in a list of them. */
  function quoteRow(quote, { withBook = false } = {}) {
    const source = [withBook && (quote.bookTitle || 'A book that is gone'), withBook && quote.bookBy, quote.page && `p. ${quote.page}`].filter(Boolean)
    return h('li', {},
      h('blockquote', {}, quote.conflictOf && h('span.badge', {}, 'Conflict copy'), quote.text),
      h('div.row', {},
        withBook && quote.bookTitle
          ? h('button.link.source', { type: 'button', onclick: () => openBook(quote.book) }, source.join(' · '))
          : h('span.source', {}, quote.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), source.join(' · ')),
        h('span.spacer'),
        h('button', { type: 'button', 'aria-label': `Edit quote: ${quote.text.slice(0, 40)}`, onclick: () => editQuote(quote.id) }, 'Edit'),
        h('button', { type: 'button', 'aria-label': `Delete quote: ${quote.text.slice(0, 40)}`, onclick: () => trashQuote(quote) }, 'Delete'),
      ),
    )
  }

  // In place of "nothing here" while the books are still on their way to this browser.
  const fetchingText = 'Fetching your books…'

  /** Shows which books are chosen: on their rows, which stay in place, and over the list. */
  function renderPicked() {
    items.classList.toggle('selecting', selecting)
    for (const item of items.querySelectorAll('li[data-id]')) {
      const chosen = picked.has(item.dataset.id)
      const button = item.querySelector('button.what')
      item.classList.toggle('picked', chosen)
      if (selecting) {
        button.setAttribute('role', 'checkbox')
        button.setAttribute('aria-checked', String(chosen))
      } else {
        button.removeAttribute('role')
        button.removeAttribute('aria-checked')
      }
    }
    selectBar.classList.toggle('hidden', !listedIds.length)
    listCount.textContent = howMany(listedIds.length)
    pickCount.textContent = `${picked.size} selected`
    pickAllButton.textContent = picked.size === listedIds.length ? 'Select none' : `Select all ${listedIds.length}`
    deletePickedButton.disabled = !picked.size
    for (const element of [listCount, selectButton]) element.classList.toggle('hidden', selecting)
    for (const element of [pickCount, pickAllButton, deletePickedButton, doneButton]) element.classList.toggle('hidden', !selecting)
  }

  function startSelecting() {
    selecting = true
    lastPicked = null
    renderPicked()
    pickAllButton.focus()
  }

  function stopSelecting() {
    selecting = false
    picked.clear()
    renderPicked()
  }

  /** Ticks a book, or unticks it; with Shift, everything between it and the one before is ticked. */
  function pick(id, range) {
    const [from, to] = [listedIds.indexOf(lastPicked), listedIds.indexOf(id)].sort((a, b) => a - b)
    if (range && from >= 0) for (const each of listedIds.slice(from, to + 1)) picked.add(each)
    else if (!picked.delete(id)) picked.add(id)
    lastPicked = id
    renderPicked()
  }

  function pickAll() {
    if (picked.size === listedIds.length) picked.clear()
    else for (const id of listedIds) picked.add(id)
    renderPicked()
  }

  /** Puts the chosen books in the bin, all of them to be taken back at once. */
  function trashPicked() {
    let moved = []
    if (!attempt(() => { moved = books.trashBooks([...picked]) })) return
    stopSelecting()
    if (moved.length) say(`${howMany(moved.length)} moved to the bin.`, ['Undo', () => attempt(() => books.restoreBooks(moved))])
  }

  function renderList() {
    const text = find.value
    let rows
    listedIds = []
    if (view === 'bin') {
      rows = [
        ...books.bin().map((book) =>
          h('li.binned', {},
            h('span.what', {}, coverOfBook(book), h('span.text', {}, h('span.title', {}, book.title), h('span.meta', {}, `Deleted ${new Date(book.trashedAt).toLocaleDateString()}${[book.quotes && howMany(book.quotes, 'quote'), book.photos && howMany(book.photos, 'photo')].filter(Boolean).map((what) => ` · with ${what}`).join('')}`))),
            h('button', { type: 'button', 'aria-label': `Restore: ${book.title}`, onclick: () => restore(book) }, 'Restore'))),
        ...books.quoteBin().map((quote) =>
          h('li.binned', {},
            h('span.what', {}, h('span.text', {}, h('span.title', {}, `“${quote.text.slice(0, 120)}”`), h('span.meta', {}, `Quote from ${quote.bookTitle || 'a book that is gone'} · deleted ${new Date(quote.trashedAt).toLocaleDateString()}`))),
            h('button', { type: 'button', 'aria-label': `Restore quote: ${quote.text.slice(0, 40)}`, onclick: () => attempt(() => books.restoreQuote(quote.id)) }, 'Restore'))),
      ]
      if (!rows.length) rows.push(h('li.none', {}, 'The bin is empty.'))
    } else if (view === 'quotes') {
      rows = books.quotes(text).map((quote) => quoteRow(quote, { withBook: true }))
      if (!rows.length) rows.push(h('li.none', {}, books.fetching ? fetchingText : text.trim() ? 'No quote with that in it.' : 'No quotes yet. Open a book to keep a passage out of it.'))
    } else if (view === 'photos') {
      const photos = books.photos()
      rows = photos.map((photo, at) => photoTile(photo, photos, at, { withBook: true }))
      if (!rows.length) rows.push(h('li.none', {}, books.fetching ? fetchingText : 'No photos yet. Open a book to add one.'))
    } else {
      const { sort, descending } = order()
      // What is being put together is what is looked for, also while it changes a saved view.
      const query = searching() ? builder.query : savedView()?.query
      const asked = view === 'search' ? { query } : 'saved' in view ? { query, text } : { ...view, text }
      const found = books.list({ ...asked, sort, descending })
      rows = found.map((book) => row(book, { where: !view.shelf }))
      listedIds = found.map(({ id }) => id)
      sortSelect.value = sort
      // A shelf's own order has one way only.
      sortWay.disabled = sort === 'shelf'
      sortWay.textContent = descending && sort !== 'shelf' ? '↓' : '↑'
      sortWay.setAttribute('aria-label', descending && sort !== 'shelf' ? 'Descending: the last first' : 'Ascending: the first first')
      sortWay.title = sortWay.getAttribute('aria-label')
      if (!rows.length) {
        const nothing = searching() ? 'No book fits this search.'
          : text.trim() ? 'No book with that in it here.'
          : 'saved' in view ? 'No book fits this view.'
          : view.shelf === 'reading' ? 'Nothing is being read. Start a book from “To read”, or add one.'
          : view.shelf === 'want' ? 'Nothing is waiting to be read.'
          : view.shelf === 'read' ? 'Nothing has been read yet.'
          : 'No books yet. Add the first one.'
        rows.push(h('li.none', {}, books.fetching ? fetchingText : nothing))
      }
    }
    items.className = view === 'quotes' ? 'quotes all' : view === 'photos' ? 'photos all' : 'books'
    items.replaceChildren(...rows)
    // Only what is listed can be chosen: nothing is deleted that is not seen here.
    if (!listedIds.length) selecting = false
    const listed = new Set(listedIds)
    for (const id of [...picked]) if (!selecting || !listed.has(id)) picked.delete(id)
    renderPicked()
  }

  function renderBook() {
    const book = books.book(openId)
    if (!book) return
    const facts = [book.publisher, book.year, book.pages && howMany(book.pages, 'page'), book.language, book.isbn && `ISBN ${book.isbn}`].filter(Boolean)
    const chips = [
      ...book.genres.map((genre) => h('button.tag.genre', { type: 'button', title: `Every book of the genre ${genre}`, onclick: () => open({ genre }) }, genre)),
      ...book.tags.map((tag) => h('button.tag', { type: 'button', onclick: () => open({ tag }) }, `#${tag}`)),
    ]
    let standing
    let actions
    if (book.status === 'reading') {
      standing = book.started ? `Reading since ${dayWords(book.started)}` : 'Reading'
      actions = [
        h('button.primary', { type: 'button', onclick: () => finish(book) }, 'Finished'),
        h('button', { type: 'button', onclick: () => putBack(book) }, 'Put back'),
      ]
    } else if (book.status === 'read') {
      standing = `${book.finished ? `Finished ${dayWords(book.finished)}` : 'Read'}${book.timesRead > 1 ? ` · read ${book.timesRead} times` : ''}`
      actions = [h('button', { type: 'button', onclick: () => start(book) }, 'Read again')]
    } else {
      standing = 'To read'
      actions = [
        h('button.primary', { type: 'button', onclick: () => start(book) }, 'Start reading'),
        h('button', { type: 'button', onclick: () => finish(book, false) }, 'Already read'),
      ]
    }
    info.replaceChildren(
      coverOfBook(book),
      h('div.text', {},
        book.conflictOf && h('p.hint', {}, 'A conflict copy: this book was changed on two devices at once and both versions were kept. Keep the right one and delete the other.'),
        h('h3.title', {}, book.title),
        book.authors.length > 0 && h('p.by', {}, book.authors.join(', ')),
        facts.length > 0 && h('p.facts', {}, facts.join(' · ')),
        chips.length > 0 && h('p.tags', {}, chips),
        h('p.standing', {}, book.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), standing),
        h('div.actions', {}, actions),
        rateControl(book),
      ),
    )
    pageForm.classList.toggle('hidden', book.status !== 'reading')
    pageOf.textContent = book.pages ? `of ${book.pages}` : ''
    if (document.activeElement !== pageInput) pageInput.value = book.page || ''
    const past = book.readings.filter((reading) => reading.done)
    more.replaceChildren(
      ...(book.notes ? [h('h3', {}, 'Notes'), h('p.notes', {}, book.notes)] : []),
      ...(past.length ? [h('h3', {}, 'Read'), h('ul.readings', {}, past.map((reading) => h('li', {}, readingText(reading))))] : []),
    )
    const photos = books.photosOf(book.id)
    photoGrid.replaceChildren(...photos.map((photo, at) => photoTile(photo, photos, at)))
    const quotes = books.quotesOf(book.id)
    quoteList.replaceChildren(...(quotes.length ? quotes.map((quote) => quoteRow(quote)) : [h('li.none', {}, 'No quotes out of this book yet.')]))
  }

  function renderPane() {
    drawnOn = today()
    const book = openId && books.book(openId)
    // Deleted for good, here or on another device: back to the list.
    if (openId && !book) openId = null
    heading.textContent = book ? book.title : viewName()
    upButton.textContent = `‹ ${viewName()}`
    upButton.classList.toggle('hidden', !book)
    pane.classList.toggle('reading', !!book)
    addButton.classList.toggle('hidden', !!book || view === 'bin' || view === 'quotes' || view === 'photos')
    editButton.classList.toggle('hidden', !book)
    deleteButton.classList.toggle('hidden', !book)
    emptyBinButton.classList.toggle('hidden', !!book || view !== 'bin')
    const listed = !book && view !== 'bin' && view !== 'photos'
    tools.classList.toggle('hidden', !listed)
    // The form of a search has its own words to look for.
    find.classList.toggle('hidden', view === 'search')
    find.placeholder = view === 'quotes' ? 'Search the quotes' : 'Search title, author, genre, tag, notes'
    sortSelect.classList.toggle('hidden', view === 'quotes')
    sortWay.classList.toggle('hidden', view === 'quotes')
    searchBox.classList.toggle('hidden', !!book || !searching())
    savedLine.classList.toggle('hidden', !!book || !view?.saved || !!changing)
    if (!book && view?.saved) savedWords.textContent = savedView()?.description || 'This search cannot be read.'
    if (!book && searching()) renderSearch()
    items.classList.toggle('hidden', !!book)
    if (book) selectBar.classList.add('hidden')
    detail.classList.toggle('hidden', !book)
    if (book) renderBook()
    else renderList()
  }

  function render() {
    // A tag no book carries any more: back to all books. An emptied bin likewise.
    if (typeof view === 'object' && 'tag' in view && !books.tags().some(({ tag }) => tag === view.tag)) view = { shelf: '' }
    // A genre no book is of any more, a view deleted on another device: likewise.
    // The core says which genre it is, whatever its capitals here.
    if (typeof view === 'object' && 'genre' in view) {
      const genre = books.genreNamed(view.genre)
      if (!genre) view = { shelf: '' }
      else if (genre !== view.genre) view = { genre }
    }
    if (view?.saved && !savedView()) {
      view = { shelf: '' }
      changing = null
    }
    if (view === 'bin' && !books.counts().binned) view = { shelf: '' }
    renderViews()
    renderPane()
    viewer?.refresh()
    if (editing?.dialog.isConnected) editing.refresh?.()
    if (settingsShown?.dialog.isConnected) settingsShown.refresh()
  }

  /**
   * The stars a book is given with. A star is one button, or two where
   * half stars can be given: its left half is the half star. The one the
   * book has takes the rating away. A half the book has is shown either way.
   */
  function rateControl(book) {
    const rating = book.rating || 0
    const halves = books.settings().halfStars
    const give = (stars) =>
      h('button', { type: 'button', 'aria-pressed': String(stars <= rating), 'aria-label': howMany(stars, 'star'), title: howMany(stars, 'star'), onclick: () => attempt(() => books.rate(book.id, stars === rating ? 0 : stars)) })
    return h(halves ? 'div.rate.halves' : 'div.rate', { role: 'group', 'aria-label': 'Rating' },
      [1, 2, 3, 4, 5].map((n) =>
        h('span.star', {},
          h('span.shape', { 'aria-hidden': 'true' }, rating >= n ? '★' : rating >= n - 0.5 ? h('span.half', {}, '☆') : '☆'),
          halves ? [give(n - 0.5), give(n)] : give(n))))
  }

  /**
   * A photo in a grid: its small picture, which opens the photo itself
   * among `photos`. With `withBook`, the book it is of is named below,
   * and that leads to the book.
   */
  function photoTile(photo, photos, at, { withBook = false } = {}) {
    const url = books.thumb(photo.id)
    const what = withBook ? `Photo of ${photo.bookTitle}` : `Photo ${at + 1} of ${photos.length}`
    return h('li', {},
      h('button.thumb', { type: 'button', 'aria-label': what, title: what, onclick: () => showPhoto(photos.map(({ id }) => id), at) },
        url ? h('img', { src: url, alt: '', loading: 'lazy' }) : h('span.none', { 'aria-hidden': 'true' }, '?'),
        photo.unsent && h('span.unsent', { title: 'Not yet on the server' }, '●')),
      withBook && h('button.link.of', { type: 'button', onclick: () => openBook(photo.book) }, photo.bookTitle))
  }

  /** Keeps the chosen pictures with the open book: each is sent to the server as it is. */
  async function addPhotos(files) {
    const book = openId
    const failed = []
    photoMessage.textContent = ''
    sending += files.length
    tellUnsent()
    for (const [at, file] of files.entries()) {
      const which = files.length > 1 ? `photo ${at + 1} of ${files.length}` : 'the photo'
      const said = (sent) => { if (openId === book) photoMessage.textContent = `Sending ${which}… ${Math.round((sent / file.size) * 100)}%` }
      try {
        said(0)
        await books.addPhoto(book, file, said)
      } catch (error) {
        failed.push(`${file.name || 'A photo'} was not added: ${error?.message || error}`)
      }
      sending -= 1
    }
    tellUnsent()
    if (openId === book) photoMessage.textContent = failed.join('\n')
    else if (failed.length) say(failed.join(' '))
  }

  /**
   * Shows a photo itself, large: `ids` are the photos it is one of, and
   * `at` which. It is fetched from the server and opened here; until it
   * is there, and when it cannot be had, its small picture stands in.
   */
  function showPhoto(ids, at) {
    viewer?.close()
    const dialog = h('dialog.settings.photo')
    const title = h('strong')
    const of = h('button.link.of', { type: 'button', onclick: () => { const { book } = photo(); close(); openBook(book) } })
    const picture = h('img', { alt: '' })
    const note = h('p.hint', { role: 'status' })
    const previous = h('button', { type: 'button', 'aria-label': 'Previous photo', title: 'Previous photo', onclick: () => go(-1) }, '‹')
    const next = h('button', { type: 'button', 'aria-label': 'Next photo', title: 'Next photo', onclick: () => go(1) }, '›')
    const download = h('a.button', {}, 'Download')
    const remove = h('button.danger', { type: 'button', onclick: () => deletePhoto() }, 'Delete')
    /** What is being fetched, and the address the fetched photo is shown from. */
    let request = null
    let url = null
    const all = () => new Map([...books.photos(), ...(openId ? books.photosOf(openId) : [])].map((each) => [each.id, each]))
    const photo = () => all().get(ids[at])
    const drop = () => {
      request?.abort()
      request = null
      if (url) URL.revokeObjectURL(url)
      url = null
    }
    const close = () => {
      drop()
      if (viewer?.dialog === dialog) viewer = null
      dialog.remove()
    }
    const describe = () => {
      const shown = photo()
      title.textContent = `Photo ${at + 1} of ${ids.length}`
      of.textContent = shown.bookTitle
      // In the book itself there is no need to say whose photo it is.
      of.classList.toggle('hidden', openId === shown.book)
      previous.disabled = at === 0
      next.disabled = at === ids.length - 1
    }
    async function load() {
      drop()
      const shown = photo()
      describe()
      picture.src = books.thumb(shown.id) || ''
      picture.classList.add('small')
      download.removeAttribute('href')
      download.classList.add('hidden')
      note.replaceChildren(`Fetching the photo (${weight(shown.size)})…`)
      const mine = (request = new AbortController())
      try {
        const { picture: blob, kept } = await books.photo(shown.id, mine.signal)
        if (mine.signal.aborted) return
        // It shows and downloads either way; what is missing is the copy for when there is no network.
        const unkept = kept ? '' : 'This browser has no room to keep the photo for offline: it is fetched again next time.'
        url = URL.createObjectURL(blob)
        download.href = url
        download.download = `${shown.bookTitle || 'photo'} ${at + 1}.${photoEnding(shown.mime)}`
        download.classList.remove('hidden')
        // Not every browser draws every kind of picture: a phone's HEIC is one many do not.
        const shows = await new Promise((resolve) => {
          const probe = new Image()
          probe.onload = () => resolve(true)
          probe.onerror = () => resolve(false)
          probe.src = url
        })
        if (mine.signal.aborted) return
        if (shows) {
          picture.src = url
          picture.classList.remove('small')
          note.replaceChildren(unkept)
        } else note.replaceChildren(`This browser cannot show this kind of picture. Download it to open it in another app. ${unkept}`.trim())
      } catch (error) {
        if (mine.signal.aborted) return
        const offline = error instanceof TypeError
        note.replaceChildren(
          offline ? 'The photo could not be fetched: the server cannot be reached. ' : `The photo could not be fetched: ${error?.message || error} `,
          h('button.link', { type: 'button', onclick: () => load() }, 'Try again'))
      }
    }
    const go = (by) => {
      if (at + by < 0 || at + by >= ids.length) return
      at += by
      load()
    }
    function deletePhoto() {
      // The one that was asked about, whatever is shown when the answer comes.
      const id = ids[at]
      if (!confirm('Delete this photo for good?\n\nA photo does not go to the bin. This cannot be undone.')) return
      if (!all().has(id)) return
      if (!attempt(() => books.deletePhoto(id))) return
      say('The photo is deleted.')
    }
    viewer = {
      dialog,
      close,
      // Photos come and go with a sync, and with what is deleted here: the one shown may be gone.
      refresh: () => {
        const shown = ids[at]
        const here = all()
        ids = ids.filter((id) => here.has(id))
        if (!ids.length) return close()
        if (ids.includes(shown)) {
          at = ids.indexOf(shown)
          describe()
        } else {
          at = Math.min(at, ids.length - 1)
          load()
        }
      },
    }
    dialog.append(
      h('header.bar', {}, title, of, h('span.spacer'), previous, next, download, remove, h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {}, picture, note),
    )
    dialog.addEventListener('keydown', (event) => {
      if (event.key === 'ArrowLeft') go(-1)
      if (event.key === 'ArrowRight') go(1)
    })
    dialog.addEventListener('close', close)
    shell.append(dialog)
    dialog.showModal()
    load()
  }

  /** Leaves the open book, unless something typed there would be lost. */
  function leaveBook() {
    if (openId && quoteText.value.trim() && !confirm('Discard the quote you typed?')) return false
    openId = null
    quoteText.value = ''
    quotePage.value = ''
    quoteMessage.textContent = ''
    pageMessage.textContent = ''
    photoMessage.textContent = ''
    tellUnsent()
    return true
  }

  function open(target) {
    if (!leaveBook()) return
    // Search, chosen again while a search is being put together, leaves it as it is.
    const again = target === 'search' && view === 'search'
    // A genre is one genre however a book writes it: "Science Fiction" opens "Science fiction".
    view = target?.genre ? { genre: books.genreNamed(target.genre) ?? target.genre } : target
    changing = null
    selecting = false
    find.value = ''
    searchMessage.textContent = ''
    if (target === 'search' && !again) {
      builder.open(null)
      viewNameInput.value = ''
      searchOrder = AS_SHELVED
    }
    shell.dataset.open = 'note'
    render()
    if (target === 'search' && !again) builder.focus()
  }

  /** Opens the form on the search of the saved view that is listed. */
  function changeView() {
    const saved = savedView()
    if (!saved) return
    changing = { name: saved.name, query: saved.query, warned: '' }
    find.value = ''
    searchMessage.textContent = ''
    builder.open(saved.query)
    viewNameInput.value = saved.name
    render()
    builder.focus()
  }

  /** Leaves the form: a view is as it was saved, and a search that was not saved is gone. */
  function closeSearch() {
    if (changing) {
      changing = null
      render()
    } else open({ shelf: '' })
  }

  function renderSearch() {
    const { description, blank } = describeBookQuery(builder.query)
    searchTitle.textContent = changing ? 'Edit view' : 'New search'
    searchWords.textContent = blank ? 'Say what to look for: every line narrows the books below.' : description
    saveViewButton.textContent = changing ? 'Save view' : 'Save as view'
    saveViewButton.disabled = !viewNameInput.value.trim() || blank
    deleteViewButton.classList.toggle('hidden', !changing)
  }

  function saveView() {
    searchMessage.textContent = ''
    if (!viewNameInput.value.trim() || describeBookQuery(builder.query).blank) return
    const name = viewNameInput.value.trim()
    let saved = null
    if (changing) {
      // Of a view that is there, only what was changed here is written: what
      // another device made of the rest while the form was open stays.
      const now = savedView()
      const said = {}
      if (name !== changing.name) said.name = name
      if (!same(builder.query, changing.query)) said.query = builder.query
      const both = [
        'name' in said && now.name !== changing.name && now.name !== name && 'the name',
        'query' in said && !same(now.query, changing.query) && !same(now.query, builder.query) && 'the search',
      ].filter(Boolean)
      if (both.length && changing.warned !== both.join()) {
        changing.warned = both.join()
        searchMessage.textContent = changedElsewhere(both)
        return
      }
      if (!attempt(() => { saved = books.saveView(view.saved, said) }, searchMessage)) return
    } else {
      if (!attempt(() => { saved = books.saveView(null, { name, query: builder.query, ...order() }) }, searchMessage)) return
    }
    view = { saved }
    changing = null
    render()
  }

  function deleteView() {
    const saved = savedView()
    if (!saved || !confirm(`Delete the view “${saved.name}”?\n\nThe books it shows are not touched.`)) return
    if (!attempt(() => books.deleteView(saved.id), searchMessage)) return
    say(`The view “${saved.name}” is deleted.`)
  }

  function openBook(id) {
    if (id === openId || !books.book(id) || !leaveBook()) return
    openId = id
    shell.dataset.open = 'note'
    render()
    pane.querySelector('.sheet').scrollTop = 0
  }

  function closeBook() {
    if (leaveBook()) render()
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

  const undo = (before) => ['Undo', () => attempt(() => books.restoreReadings(before))]

  function start(book) {
    if (attempt(() => books.startReading(book.id))) say(`Reading “${book.title}”.`, undo(book))
  }

  function finish(book, dated = true) {
    if (attempt(() => books.finishReading(book.id, dated))) say(`“${book.title}” is read.`, undo(book))
  }

  function putBack(book) {
    if (attempt(() => books.stopReading(book.id))) say(`“${book.title}” is put back.`, undo(book))
  }

  function setPage() {
    pageMessage.textContent = ''
    const page = Number(pageInput.value) || 0
    if (!Number.isInteger(page) || page < 0) {
      pageMessage.textContent = 'A page is a whole number.'
      return
    }
    const book = books.book(openId)
    if (!attempt(() => books.setPage(openId, page), pageMessage)) return
    pageInput.blur()
    if (book?.pages && page === book.pages) say('That is the last page.', ['Finished', () => finish(books.book(openId))])
  }

  function addQuote() {
    quoteMessage.textContent = ''
    if (!attempt(() => books.saveQuote(null, openId, quoteText.value, quotePage.value), quoteMessage)) return
    quoteText.value = ''
    quotePage.value = ''
    tellUnsent()
    quoteText.focus()
  }

  function trashQuote(quote) {
    if (attempt(() => books.trashQuote(quote.id))) say('The quote is in the bin.', ['Undo', () => attempt(() => books.restoreQuote(quote.id))])
  }

  function trash(id) {
    const book = books.book(id)
    if (!book || !leaveBook()) return
    if (attempt(() => books.trashBook(id))) say(`“${book.title}” is in the bin.`, ['Undo', () => attempt(() => books.restoreBook(id))])
  }

  function restore(book) {
    if (attempt(() => books.restoreBook(book.id))) say(`“${book.title}” is back under ${shelfName(book.status)}.`)
  }

  function emptyBin() {
    const n = books.bin().length
    const quotes = books.quoteBin().length
    const what = [n && howMany(n), quotes && howMany(quotes, 'quote')].filter(Boolean).join(' and ')
    if (!what || !confirm(`Delete ${what} for good?\n\nA book goes with its quotes, its cover and its photos. This cannot be undone.`)) return
    if (attempt(() => books.emptyBin())) say(`${what} deleted for good.`)
  }

  /** A small dialog in which a quote is changed. */
  function editQuote(id) {
    const quote = books.quote(id)
    if (!quote) return
    const dialog = h('dialog.settings.task')
    const close = () => dialog.remove()
    const text = h('textarea', { name: 'text', rows: '6', 'aria-label': 'Quote' }, quote.text)
    const page = h('input', { type: 'text', name: 'page', value: quote.page, maxlength: '20', autocomplete: 'off' })
    const message = h('p.message', { role: 'status' })
    const onsubmit = (event) => {
      event.preventDefault()
      if (attempt(() => books.saveQuote(id, quote.book, text.value, page.value), message)) close()
    }
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Quote'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('form.body.fields', { onsubmit },
        quote.conflictOf && h('p.hint', {}, 'A conflict copy: this quote was changed on two devices at once and both versions were kept. Keep the right one and delete the other.'),
        text, h('label', {}, 'Page', page), message,
        h('div.actions', {}, h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Cancel'), h('button.primary', { type: 'submit' }, 'Save'))),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    text.focus()
  }

  /** The way to a new book: looked up at Open Library, or typed in. */
  function addBook() {
    editing?.close()
    const dialog = h('dialog.settings.task.lookup')
    const close = () => dialog.remove()
    const typed = h('input', { type: 'search', name: 'lookup', placeholder: 'ISBN, or title and author', 'aria-label': 'ISBN, or title and author', autocomplete: 'off' })
    const look = h('button.primary', { type: 'submit' }, 'Look up')
    const message = h('p.message', { role: 'status' })
    const found = h('ul.found')
    let asked = 0
    const onsubmit = async (event) => {
      event.preventDefault()
      const mine = ++asked
      message.textContent = ''
      look.disabled = true
      try {
        found.replaceChildren(h('li.none', {}, 'Asking Open Library…'))
        const results = await books.lookUp(typed.value)
        if (mine !== asked || !dialog.isConnected) return
        found.replaceChildren(...results.map((book) =>
          h('li', {}, h('button', { type: 'button', onclick: () => { close(); edit(null, book) } },
            h('span.title', {}, book.title),
            h('span.hint', {}, [book.authors.join(', '), book.year, book.publisher, book.language].filter(Boolean).join(' · ')),
            book.genres.length > 0 && h('span.hint.genres', {}, book.genres.join(' · ')),
            book.known && h('span.badge', {}, 'Already in your books')))))
        if (!results.length) found.replaceChildren(h('li.none', {}, 'Open Library knows no such book. Try other words, or type it in.'))
      } catch (error) {
        if (mine !== asked) return
        found.replaceChildren()
        message.textContent = error?.message || String(error)
      } finally {
        if (mine === asked) look.disabled = false
      }
    }
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Add a book'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('form.body.fields', { onsubmit },
        h('div.row', {}, typed, look),
        h('p.hint', {}, 'Looking up sends what you type here to openlibrary.org, which is not your server. Nothing of your account or of your other books goes with it.'),
        message,
        found,
        h('hr'),
        h('button', { type: 'button', onclick: () => { close(); edit(null) } }, 'Type it in instead'),
      ),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    typed.focus()
  }

  /**
   * The form a book is written in: that of the book `id`, or of a new one,
   * which `filled` (a book Open Library found) fills in.
   */
  function edit(id, filled = null) {
    const book = id ? books.book(id) : null
    if (id && !book) return
    editing?.close()
    const from = book || { title: '', authors: [], publisher: '', year: '', pages: null, isbn: '', language: '', genres: [], tags: [], rating: null, notes: '', ...filled }
    const dialog = h('dialog.settings.task.bookform')
    const title = h('input', { type: 'text', name: 'title', value: from.title, maxlength: '500', autocomplete: 'off' })
    const authors = h('input', { type: 'text', name: 'authors', value: from.authors.join(', '), autocomplete: 'off' })
    const publisher = h('input', { type: 'text', name: 'publisher', value: from.publisher, autocomplete: 'off' })
    const year = h('input', { type: 'text', name: 'year', value: from.year, inputmode: 'numeric', maxlength: '4', autocomplete: 'off' })
    const pages = h('input', { type: 'number', name: 'pages', value: from.pages || '', min: '1', max: '99999', inputmode: 'numeric' })
    const isbn = h('input', { type: 'text', name: 'isbn', value: from.isbn, autocomplete: 'off' })
    // The languages the other books are in are offered, so that one is always named the same way.
    const spoken = [...new Set(books.books('', '', '').map((each) => each.language).filter(Boolean))].sort((a, b) => a.localeCompare(b))
    const languages = h('datalist', { id: 'book-languages' }, spoken.map((name) => h('option', { value: name })))
    const language = h('input', { type: 'text', name: 'language', value: from.language, maxlength: '60', autocomplete: 'off', list: 'book-languages' })
    // The genres the other books are of can be had with a click, for the same reason.
    const genres = h('input', { type: 'text', name: 'genres', value: from.genres.join(', '), autocomplete: 'off', oninput: () => showGenres() })
    const genresHint = filled?.genres?.length ? 'What Open Library files the book under most. ' : ''
    const genreChoices = h('span.choices', { role: 'group', 'aria-label': 'Genres of your other books' })
    const sameGenre = (a, b) => a.toLowerCase() === b.toLowerCase()
    const showGenres = () => {
      const have = splitGenres(genres.value)
      genreChoices.replaceChildren(...books.genres().map(({ genre }) => {
        const pressed = have.some((each) => sameGenre(each, genre))
        return h('button.tag.genre', { type: 'button', 'aria-pressed': String(pressed), onclick: () => {
          genres.value = (pressed ? have.filter((each) => !sameGenre(each, genre)) : [...have, genre]).join(', ')
          showGenres()
          tellUnsent()
        } }, genre)
      }))
    }
    showGenres()
    const tags = h('input', { type: 'text', name: 'tags', value: from.tags.join(' '), autocomplete: 'off', autocapitalize: 'none' })
    // Half stars are offered where the account has them; a half the book has already is there either way.
    // The setting is the account's, and can change on another device while the form is open: then the
    // choices follow it. What is chosen stays chosen, and so stays a choice.
    const rating = h('select', { name: 'rating' })
    const showRatings = (chosen) => {
      const has = book ? books.book(book.id)?.rating : null
      const halves = books.settings().halfStars
      const steps = [5, 4.5, 4, 3.5, 3, 2.5, 2, 1.5, 1, 0.5].filter((n) => Number.isInteger(n) || halves || n === from.rating || n === has || n === chosen)
      // Only when they differ: a list that is open is not to close under the hand.
      if (rating.dataset.steps === steps.join()) return
      rating.dataset.steps = steps.join()
      rating.replaceChildren(h('option', { value: '0' }, 'Not rated'), ...steps.map((n) => h('option', { value: String(n) }, `${starsText(n)}  ${n}`)))
      rating.value = String(chosen || 0)
    }
    showRatings(from.rating)
    const notes = h('textarea', { name: 'notes', rows: '4' }, from.notes)
    // Only a new book is put on a shelf here: one that is there has its readings below.
    const shelf = h('select', { name: 'shelf' }, h('option', { value: 'want' }, 'To read'), h('option', { value: 'reading' }, 'Reading, from today'), h('option', { value: 'read' }, 'Read, some day'))

    // The cover: the one it has, another that was chosen, or none.
    let cover = { kind: 'keep' }
    /** The cover Open Library has for the book it found, on its way. */
    let fetching = null
    const preview = h('span.preview')
    const choose = h('input', { type: 'file', name: 'cover', accept: 'image/*', hidden: true, 'aria-label': 'Cover picture' })
    const removeCover = h('button', { type: 'button', onclick: () => { cover = { kind: 'remove' }; fetching = null; showCover(); tellUnsent() } }, 'Remove')
    const coverHint = h('span.hint')
    const showCover = () => {
      const url = cover.kind === 'set' ? coverUrl(cover.bytes) : cover.kind === 'keep' && book ? books.cover(book) : null
      preview.replaceChildren(url ? h('img.cover', { src: url, alt: 'Cover' }) : h('span.cover.none', {}, '—'))
      removeCover.classList.toggle('hidden', !url)
    }
    choose.addEventListener('change', async () => {
      const file = choose.files[0]
      choose.value = ''
      if (!file) return
      coverHint.textContent = ''
      try {
        const bytes = await coverOf(file)
        fetching = null
        cover = { kind: 'set', bytes }
        showCover()
        tellUnsent()
      } catch (error) {
        coverHint.textContent = error?.message || String(error)
      }
    })
    if (!book && filled?.coverUrl) {
      coverHint.textContent = 'Fetching the cover…'
      const mine = (fetching = books.fetchCover(filled.coverUrl))
      mine.then((bytes) => {
        if (fetching !== mine) return
        coverHint.textContent = bytes ? '' : 'The cover could not be fetched.'
        if (!bytes || !dialog.isConnected) return
        fetching = null
        cover = { kind: 'set', bytes }
        showCover()
      })
    }
    showCover()

    // Every time it was read, each with its days.
    let readings = (book?.readings || []).map((reading) => ({ ...reading }))
    const readingRows = h('ul.readings')
    const showReadings = () => {
      readingRows.replaceChildren(...readings.map((reading, at) => {
        const finish = h('input', { type: 'date', value: reading.finish, disabled: !reading.done, 'aria-label': `Finished, reading ${at + 1}`, onchange: () => { reading.finish = finish.value } })
        const start = h('input', { type: 'date', value: reading.start, 'aria-label': `Started, reading ${at + 1}`, onchange: () => { reading.start = start.value } })
        const done = h('input', { type: 'checkbox', checked: reading.done, onchange: () => { reading.done = done.checked; if (!done.checked) reading.finish = ''; showReadings(); tellUnsent() } })
        return h('li', {},
          h('span.days', {}, start, h('span', { 'aria-hidden': 'true' }, '–'), finish),
          h('label.check', {}, done, 'Finished'),
          h('button', { type: 'button', 'aria-label': `Remove reading ${at + 1}`, onclick: () => { readings = readings.filter((each) => each !== reading); showReadings(); tellUnsent() } }, 'Remove'))
      }))
    }
    showReadings()
    // The readings are written only when they were changed here, so that one
    // another device added while the form was open is not taken out again.
    const readingsBefore = JSON.stringify(readings)
    const addReading = h('button', { type: 'button', onclick: () => { readings = [...readings, { id: '', start: '', finish: '', done: true }]; showReadings(); tellUnsent() } }, 'Add a reading')

    const message = h('p.message', { role: 'status' })
    const typed = () => ({
      title: title.value,
      authors: splitNames(authors.value),
      publisher: publisher.value,
      year: year.value,
      pages: Number(pages.value) || null,
      isbn: isbn.value,
      language: language.value,
      genres: splitGenres(genres.value),
      tags: splitTags(tags.value),
      rating: Number(rating.value) || null,
      notes: notes.value,
      ...(book && JSON.stringify(readings) !== readingsBefore ? { readings } : {}),
    })
    /** What the form held when it opened. */
    const opened = typed()
    const before = JSON.stringify([opened, shelf.value])
    const changed = () => JSON.stringify([typed(), shelf.value]) !== before || cover.kind !== 'keep' || (!book && !!filled)
    /** What was last said to have been changed on another device too. */
    let warned = ''
    const close = () => {
      if (editing?.dialog === dialog) editing = null
      dialog.remove()
      tellUnsent()
    }
    const cancel = () => {
      if (changed() && !confirm('Discard what you typed?')) return
      close()
    }
    /**
     * Writes the book, its shelf if it is new, and its cover. Gives the
     * book's id, or nothing when it is not written: the core refuses it, or
     * something changed here was changed on another device too while the
     * form was open. That is said once, and written over only when the
     * reader saves again. With `unasked`, when the form is left without
     * the reader's say, nobody can be asked: what the other device made of
     * those fields stays, and the rest of what was typed is written.
     */
    const save = (unasked = false) => {
      const now = typed()
      message.textContent = ''
      if (book) {
        // What the form left as it found it stays as it is now, not as it was then.
        now.untouched = BOOK_FIELDS.map(([field]) => field).filter((field) => same(now[field], opened[field]))
        const current = books.book(id)
        const both = BOOK_FIELDS.filter(([field]) =>
          current && !now.untouched.includes(field) && !same(current[field], book[field]) && !same(current[field], now[field]))
        const names = both.map(([, name]) => name).join(', ')
        if (unasked) {
          // Also after the warning: it was read, perhaps, but it was not answered.
          now.untouched.push(...both.map(([field]) => field))
        } else if (both.length && warned !== names) {
          warned = names
          message.textContent = changedElsewhere(both.map(([, name]) => name))
          return null
        }
      }
      let saved = null
      if (!attempt(() => { saved = books.saveBook(id, now) }, message)) return null
      if (!book && shelf.value === 'reading') attempt(() => books.startReading(saved))
      if (!book && shelf.value === 'read') attempt(() => books.finishReading(saved, false))
      if (cover.kind === 'set') attempt(() => books.setCover(saved, cover.bytes))
      if (cover.kind === 'remove' && book) attempt(() => books.removeCover(saved))
      // A cover still on its way is the book's when it arrives.
      fetching?.then((bytes) => bytes && books.book(saved) && !books.book(saved).cover && attempt(() => books.setCover(saved, bytes)))
      return saved
    }
    const onsubmit = (event) => {
      event.preventDefault()
      if (book && !changed()) return close()
      const saved = save()
      if (!saved) return
      close()
      if (!book) {
        say(`“${books.book(saved)?.title}” is added.`)
        openBook(saved)
      }
    }
    editing = {
      dialog,
      changed,
      // After a sync: half stars may have been turned on or off elsewhere.
      refresh: () => showRatings(Number(rating.value)),
      // Leaves the form without the user's say (the page closes, the site
      // is signed out): what was typed is kept if the core will take it,
      // but not over what another device changed meanwhile.
      close: () => {
        if (changed()) save(true)
        close()
      },
    }
    dialog.append(
      h('header.bar', {}, h('strong', {}, book ? 'Book' : 'New book'), h('span.spacer'), h('button', { type: 'button', onclick: cancel }, 'Close')),
      h('form.body.fields', { onsubmit, oninput: tellUnsent },
        filled?.known && h('p.hint', {}, 'A book like this one is in your books already.'),
        h('label', {}, 'Title', title),
        h('label', {}, 'Authors', authors, h('span.hint', {}, 'Several: with a comma between them.')),
        h('div.cols', {}, h('label', {}, 'Publisher', publisher), h('label.narrow', {}, 'Year', year), h('label.narrow', {}, 'Pages', pages)),
        h('div.cols', {}, h('label', {}, 'ISBN', isbn), h('label', {}, 'Language', language, languages)),
        h('label', {}, 'Genres', genres, h('span.hint', {}, `${genresHint}Several: with a comma between them.`)),
        genreChoices,
        h('label', {}, 'Tags', tags, h('span.hint', {}, 'Several: with a space between them.')),
        !book && h('label', {}, 'Shelf', shelf),
        h('label', {}, 'Rating', rating),
        h('label', {}, 'Notes', notes),
        h('div.coverfield', { role: 'group', 'aria-label': 'Cover' },
          preview,
          h('span.buttons', {}, h('button', { type: 'button', onclick: () => choose.click() }, 'Choose a picture…'), removeCover, choose, coverHint)),
        book && h('div.readingsfield', { role: 'group', 'aria-label': 'Readings' }, h('span', {}, 'Readings'), readingRows, addReading),
        message,
        h('div.actions', {}, h('span.spacer'), h('button', { type: 'button', onclick: cancel }, 'Cancel'), h('button.primary', { type: 'submit' }, book ? 'Save' : 'Add the book')),
      ),
    )
    shell.append(dialog)
    // Escape asks before it throws away what was typed.
    dialog.addEventListener('cancel', (event) => { event.preventDefault(); cancel() })
    dialog.showModal()
    title.focus()
  }

  const coverPrivacy = 'Open Library receives each ISBN or, if needed, the title and author. A match may show a different edition.'

  function showSettings() {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const picker = h('input', { type: 'file', hidden: true, accept: '.csv,text/csv', onchange: () => {
      const file = picker.files[0]
      if (file) { close(); showImport(file) }
    } })
    const halves = h('input', { type: 'checkbox', name: 'halfStars', onchange: () => attempt(() => books.setHalfStars(halves.checked)) })
    halves.checked = books.settings().halfStars
    // The setting is the account's: another device may change it while this is open.
    const progress = h('p.hint', { role: 'status' })
    const covers = h('button', { type: 'button', onclick: () => {
      if (books.coverRun) books.coverRun.abort()
      else books.findCovers()
    } })
    const refresh = () => {
      halves.checked = books.settings().halfStars
      const running = !!books.coverRun
      covers.textContent = running ? 'Stop finding covers' : 'Find missing covers'
      covers.disabled = running ? books.coverRun.signal.aborted : !books.missingImportedCovers().length
      progress.textContent = books.coverProgress || (covers.disabled ? 'No imported books need covers.' : '')
      progress.hidden = !progress.textContent
    }
    settingsShown = { dialog, refresh }
    refresh()
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Settings'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {},
        h('label.option', {}, halves, h('span', {}, h('strong', {}, 'Half stars'), h('span.hint', {}, 'Let a book be given half a star: three and a half. Applies to all your devices. Turned off again, the half stars your books have stay.'))),
        h('hr'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Import books'), h('span.hint', {}, 'Choose a Goodreads CSV export. Custom shelves become tags. Reviews and private notes go into book notes. Existing books stay unchanged.'))),
        picker,
        h('button', { type: 'button', onclick: () => picker.click() }, 'Choose a file…'),
        h('hr'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Covers for imported books'), h('span.hint', {}, coverPrivacy + ' Keep MyBooks open while it checks. Existing covers stay unchanged.'))),
        covers, progress,
        h('hr'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Export all books'), h('span.hint', {}, 'A .json file with every book, its readings and its quotes, and the saved views, readable without mysync; covers and photos are left out. Keep one somewhere that is not this browser or your server.'))),
        h('button', { type: 'button', onclick: () => { close(); exportBooks() } }, 'Export…'),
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

  async function showImport(file) {
    const dialog = h('dialog.settings')
    let read
    const close = () => {
      read?.free()
      read = null
      dialog.remove()
    }
    const content = h('div.body', { 'aria-live': 'polite' }, 'Reading the file…')
    dialog.append(h('header.bar', {}, h('strong', {}, 'Import books'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')), content)
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    try {
      if (file.size > 16 * 1024 * 1024) throw new Error('Choose a CSV file of 16 MB or less.')
      const bytes = new Uint8Array(await file.arrayBuffer())
      if (!dialog.open) return
      read = readBooks(bytes)
      const summary = books.bookImportSummary(read)
      const message = h('p.message', { role: 'alert' })
      const find = h('input', { type: 'checkbox', name: 'findCovers' })
      const go = h('button.primary', { type: 'button', disabled: !summary.fresh, onclick: () => {
        attempt(() => {
          const added = books.importBooks(read, find.checked)
          close()
          say(`Imported ${howMany(added)}.` + (find.checked && added ? ' Check cover progress in Settings.' : ''))
        }, message)
      } }, summary.action)
      content.replaceChildren(
        h('strong', {}, summary.headline),
        ...summary.facts.map((fact) => h('p.hint', {}, fact)),
        ...(summary.fresh > 0 && !books.coverRun ? [h('label.option', {}, find,
          h('span', {}, h('strong', {}, 'Find covers after import'), h('span.hint', {}, coverPrivacy)))] : []),
        go, message,
      )
    } catch (error) {
      content.replaceChildren(h('p.message', { role: 'alert' }, error?.message || String(error)))
    }
  }

  function exportBooks() {
    const json = books.exportJson()
    const n = JSON.parse(json).books.length
    const link = h('a', { href: URL.createObjectURL(new Blob([json], { type: 'application/json' })), download: `mybooks-${new Date().toISOString().slice(0, 10)}.json` })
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

  /** Stops the work on the books and waits until all of it is stored. */
  async function shut() {
    editing?.close()
    viewer?.close()
    clearInterval(dayTimer)
    books.coverRun?.abort()
    books.stop()
    releaseTab()
    await books.writes
    records.close()
  }

  books.addEventListener('coverprogress', () => {
    if (settingsShown?.dialog.isConnected) settingsShown.refresh()
    else if (!books.coverRun) say(books.coverProgress)
  })
  books.addEventListener('change', () => { render(); tellUnsent() })
  books.addEventListener('status', () => tellUnsent())
  books.addEventListener('fetching', () => render())
  books.addEventListener('synced', ({ detail: outcome }) => {
    render()
    if (outcome.book_notice) say(outcome.book_notice)
    if (!outcome.more) books.dropLostParts()
  })
  // Reclaim abandoned uploads even when a full account requires fetching other devices' changes first.
  books.chunks.tidy()
  books.addEventListener('signedout', async () => {
    // The session ended on the server, as it does when the password is
    // changed. The books stay in this browser, unsent changes included,
    // and sync again after signing in.
    await shut()
    leaveSignedOut('mybooks', session)
  })
  window.addEventListener('pagehide', () => editing?.close())
  // "Started yesterday" is another thing tomorrow.
  const newDay = () => document.visibilityState === 'visible' && drawnOn !== today() && render()
  document.addEventListener('visibilitychange', newDay)
  const dayTimer = setInterval(newDay, 60 * 1000)

  claimTab(session, async () => {
    await shut()
    showTakenOver('mybooks')
  }, 'mybooks')

  show(shell)
  render()
  books.start()
  // For tests and for debugging in the console.
  window.mybooks = { books }
}

startApp({ app: 'mybooks', open: openBooks, signIn: showSignIn })
