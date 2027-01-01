// The books on this device: the same replica and sync as the notes app
// (notes.js), with what the core knows about books on top. A book can be
// looked up at Open Library, straight from this browser and only when the
// user asks: the core writes the question and reads the answer.

import {
  FileUpload, book_cover_limit, book_cover_side, book_lookup_requests, book_photo_limit, book_query_depth, book_thumb_limit, book_thumb_side,
  describe_book_query, read_books,
} from '../core/mysync_core.js'
import { core } from '../api.js'
import { Files } from '../files/files.js'
import { small } from '../picture.js'
import { Synced } from '../sync.js'
import { today } from '../tasks/tasks.js'

/** Where covers are fetched from, and nowhere else. */
const COVERS = 'https://covers.openlibrary.org/'

/** The shelves, as the core names them and as the screen does. */
export const SHELVES = [['reading', 'Reading'], ['want', 'To read'], ['read', 'Read']]

/** The orders a list of books can be in, as the core names them and as the screen does. */
export const SORTS = [
  ['shelf', 'As shelved'], ['title', 'Title'], ['author', 'Author'], ['year', 'Year'], ['pages', 'Pages'],
  ['rating', 'Rating'], ['added', 'Date added'], ['finished', 'Date finished'],
]

/** How deep a search of the books goes at most: its outermost group is at 0, and nothing in it is deeper than this. */
export const bookQueryDepth = () => book_query_depth()

/** What a search of the books says in words, and whether it says anything yet: `{ description, blank }`. */
export function describeBookQuery(query) {
  return JSON.parse(describe_book_query(JSON.stringify(query)))
}

/** The kinds of picture a photo of a book can be, as the core has them. */
const PHOTO_KINDS = /^image\/(jpeg|png|webp|gif|heic|heif|avif)$/
/** How much of a photo is sealed and sent at a time: a chunk, as a file's. */
const CHUNK = 4 * 1024 * 1024

/**
 * Makes a picture a cover: no longer than the core's side, a JPEG light
 * enough for it. `picture` is a Blob. Fails when it is no picture this
 * browser can read.
 */
export const coverOf = (picture) => small(picture, book_cover_side(), book_cover_limit(), 'a cover')

/** The small picture of a photo, the one a grid shows: made the same way, smaller. */
const thumbOf = (picture) => small(picture, book_thumb_side(), book_thumb_limit(), 'a grid')

/** A cover's bytes as an address a page can show. */
export function coverUrl(bytes) {
  let binary = ''
  for (let at = 0; at < bytes.length; at += 0x8000) binary += String.fromCharCode(...bytes.subarray(at, at + 0x8000))
  return `data:image/jpeg;base64,${btoa(binary)}`
}

export const readBooks = (bytes) => core(() => read_books(bytes))

export class Books extends Synced {
  constructor(options) {
    super(options)
    /** The covers shown so far, by the name the core gives each (`book.cover`). */
    this.covers = new Map()
    this.coverRun = null
    this.coverProgress = ''
    this.nextCoverSearch = 0
    /** The small pictures of the photos shown so far, by photo. A photo is never changed. */
    this.thumbs = new Map()
    /** What sends, fetches and removes a photo's chunks: the same as a file's. */
    this.chunks = new Files(this)
  }

  /** The account's settings, the same on every device: `{ halfStars, … }`. */
  settings() {
    return JSON.parse(this.replica.settings())
  }

  /** Whether a book can be given half a star. Turned off again, the halves that books have stay. */
  setHalfStars(on) {
    this.replica.set_setting('halfStars', JSON.stringify(!!on), Date.now())
    this.changed()
  }

  book(id) {
    const book = id && this.replica.book(id)
    return book ? JSON.parse(book) : null
  }

  /**
   * The books that are not in the bin: those of a shelf ('want', 'reading',
   * 'read'), or all of them for ''; with `tag`, those that carry it; with
   * `text`, those a search finds.
   */
  books(shelf = '', tag = '', text = '') {
    return JSON.parse(this.replica.books(shelf, tag, text))
  }

  /**
   * The books that are not in the bin and fit `listing`, in its order:
   * `{ shelf, tag, genre, text, query, sort, descending }`, each of them
   * optional. `query` is a search as the form in query.js makes one, and
   * `sort` one of `SORTS`.
   */
  list(listing) {
    return JSON.parse(core(() => this.replica.list_books(JSON.stringify(listing))))
  }

  /** The genres the books are of, by name: `[{ genre, count }]`. */
  genres() {
    return JSON.parse(this.replica.book_genres())
  }

  /**
   * A genre as the list of genres writes it, however it is written here:
   * "science FICTION" is "Science fiction". Nothing when no book is of it.
   */
  genreNamed(name) {
    return this.replica.book_genre(name) ?? null
  }

  /**
   * The saved searches, by name: `[{ id, name, query, description, count,
   * sort, descending }]`. One whose search this version cannot read is
   * left out, rather than shown as a view of every book.
   */
  views() {
    return JSON.parse(this.replica.book_views()).filter((view) => view.query)
  }

  /**
   * Saves a search under a name, with the order its books are shown in:
   * `view` is `{ name, query, sort, descending }`. A new view, without
   * `id`, needs a name and a search; of one that is there, what `view`
   * leaves out stays as it is now, so a form says only what it changed.
   * Says which view it is.
   */
  saveView(id, view) {
    const saved = core(() => this.replica.save_book_view(id || '', JSON.stringify(view), Date.now()))
    this.changed()
    return saved
  }

  /** Deletes a view for good; the books it shows are not touched. */
  deleteView(id) {
    core(() => this.replica.delete_book_view(id, Date.now()))
    this.changed()
  }

  bin() {
    return JSON.parse(this.replica.book_bin())
  }

  /** How many books stand where: `{ want, reading, read, quotes, photos, binned }`. */
  counts() {
    return JSON.parse(this.replica.book_counts())
  }

  /** The tags the books carry, by name: `[{ tag, count }]`. */
  tags() {
    return JSON.parse(this.replica.book_tags())
  }

  /**
   * Writes a book, a new one without `id`; `typed` is `{ title, authors,
   * publisher, year, pages, isbn, language, genres, tags, rating, notes, readings,
   * untouched }`. Without `readings` they stay as they are, and so do the
   * fields `untouched` names: those the form left as it found them, which
   * another device may have changed since. Says which book it is.
   */
  saveBook(id, typed) {
    const saved = core(() => this.replica.save_book(id || '', JSON.stringify(typed), Date.now()))
    this.changed()
    return saved
  }

  startReading(id) {
    core(() => this.replica.start_reading(id, today(), Date.now()))
    this.changed()
  }

  /** The book was read to the end: today, or on a day nobody remembers. */
  finishReading(id, dated = true) {
    core(() => this.replica.finish_reading(id, dated ? today() : '', Date.now()))
    this.changed()
  }

  /** Puts a book that is being read back where it was. */
  stopReading(id) {
    core(() => this.replica.stop_reading(id, Date.now()))
    this.changed()
  }

  /** The way back from starting, finishing or putting back; `before` is the book as it was. */
  restoreReadings(before) {
    core(() => this.replica.restore_readings(before.id, JSON.stringify(before.readings), before.page || 0, Date.now()))
    this.changed()
  }

  /** Says which page a book has been read to; 0 for none. */
  setPage(id, page) {
    core(() => this.replica.set_book_page(id, page, Date.now()))
    this.changed()
  }

  /** Gives a book half a star to five stars (3.5); 0 takes them away. */
  rate(id, stars) {
    core(() => this.replica.rate_book(id, stars, Date.now()))
    this.changed()
  }

  trashBook(id) {
    this.replica.trash_book(id, Date.now())
    this.changed()
  }

  restoreBook(id) {
    this.replica.restore_book(id, Date.now())
    this.changed()
  }

  /** Puts several books in the bin. Returns the ids of those that went: the ones to restore when it is taken back. */
  trashBooks(ids) {
    const moved = JSON.parse(this.replica.trash_books(JSON.stringify(ids), Date.now()))
    if (moved.length) this.changed()
    return moved
  }

  /** Takes several books back out of the bin. Returns how many came back. */
  restoreBooks(ids) {
    const back = this.replica.restore_books(JSON.stringify(ids), Date.now())
    if (back) this.changed()
    return back
  }

  /** Deletes what is in the bin for good. Returns how many books and quotes went. */
  emptyBin() {
    const photos = this.bin().flatMap((book) => this.photosOf(book.id)).map((photo) => this.photoManifest(photo.id))
    const gone = this.replica.empty_book_bin(Date.now())
    this.changed()
    for (const manifest of photos) this.forgetPhoto(manifest)
    return gone
  }

  /**
   * The photos kept with a book, in the order they were added:
   * `[{ id, book, bookTitle, mime, size, createdAt, unsent }]`.
   */
  photosOf(book) {
    return JSON.parse(this.replica.photos_of(book))
  }

  /** Every photo of a book that is not in the bin, the newest first. */
  photos() {
    return JSON.parse(this.replica.book_photos())
  }

  /** The small picture of a photo as an address a page can show. It is on this device with the photo's entry. */
  thumb(id) {
    if (!this.thumbs.has(id)) this.thumbs.set(id, this.replica.book_photo_thumb(id) || null)
    return this.thumbs.get(id)
  }

  /** Where a photo's chunks are, with its key: not to leave this page. */
  photoManifest(id) {
    return JSON.parse(core(() => this.replica.book_photo_manifest(id)))
  }

  /**
   * Keeps a photo with a book, as it was taken: `file` is a File or a
   * Blob. Its bytes are sealed and sent to the server chunk by chunk,
   * which needs the server; `progress` is told how many bytes went. Says
   * which photo it is.
   */
  async addPhoto(book, file, progress = () => {}) {
    if (this.stopped) throw Error('Session ended')
    if (!PHOTO_KINDS.test(file.type) || !file.size) throw Error('A photo is a JPEG, PNG, WebP, GIF, HEIC or AVIF picture.')
    if (file.size > book_photo_limit()) throw Error(`A photo takes ${Math.round(book_photo_limit() / 1024 / 1024)} MB at most.`)
    const thumb = await thumbOf(file)
    // Before anything is sent: a book that is gone keeps no photo.
    if (!this.book(book)) throw Error('The book is no longer there.')
    const upload = new FileUpload(BigInt(file.size), file.type)
    // What is sent is written down first, and stored: chunks that end up
    // with no photo (the server is full, the connection drops, the book
    // went meanwhile, the page is closed) are on the server all the same,
    // and it is asked to remove them.
    const sending = core(() => this.replica.begin_upload())
    let kept = false
    try {
      for (let offset = 0; offset < file.size; offset += CHUNK) {
        const bytes = await file.slice(offset, offset + CHUNK).arrayBuffer()
        const sealed = upload.push(new Uint8Array(bytes))
        if (this.stopped) throw Error('Session ended')
        core(() => this.replica.upload_sends(sending, upload.last_hash()))
        // Not sent unless that is stored: a chunk the server took and this
        // browser has no record of could never be asked to be removed.
        if (!(await this.persist())) throw Error(`${this.storageProblem || 'Changes cannot be saved in this browser.'} A photo is not sent while that is so.`)
        if (this.stopped) throw Error('Session ended')
        await this.chunks.request(upload.last_hash(), sealed)
        progress(Math.min(offset + CHUNK, file.size))
      }
      if (this.stopped) throw Error('Session ended')
      const id = core(() => this.replica.add_book_photo(book, upload.manifest(), thumb, Date.now()))
      kept = true
      return id
    } catch (error) {
      // A photo is sent when it is added: there is nowhere to keep it meanwhile.
      if (error instanceof TypeError) throw Error('The server could not be reached. A photo is sent to it when it is added: try again when you are online.')
      throw error
    } finally {
      upload.free()
      this.replica.end_upload(sending, kept)
      if (kept) this.changed()
      else if (!this.stopped) {
        // Asked at once where the server can be: what it kept of this counts toward the account's limit.
        this.persist()
        this.chunks.reclaim()
      }
    }
  }

  /**
   * A photo itself: fetched from the server chunk by chunk and opened
   * here. What was fetched is kept, sealed, so that the photo shows again
   * without the server, where this browser has room for it: a browser
   * that has none shows the photo all the same. Gives `{ picture, kept }`,
   * a Blob and whether it is here for offline; `signal` gives the
   * fetching up.
   */
  async photo(id, signal) {
    const manifest = this.photoManifest(id)
    const parts = []
    const { kept } = await this.chunks.stream(manifest, { pin: 'try', signal, write: (bytes) => parts.push(bytes) })
    return { picture: new Blob(parts, { type: manifest.mime }), kept }
  }

  /** Deletes a photo, for good. What the server keeps of it goes after the next sync. */
  deletePhoto(id) {
    const manifest = this.photoManifest(id)
    core(() => this.replica.delete_book_photo(id, Date.now()))
    this.thumbs.delete(id)
    this.changed()
    this.forgetPhoto(manifest)
  }

  /** Drops what this browser kept of a photo that is deleted. */
  forgetPhoto(manifest) {
    if (globalThis.caches) this.chunks.removeOffline(manifest).catch(() => {})
  }

  /**
   * For after a sync that left nothing to fetch. A cover or a photo that
   * was added here to a book another device deleted for good meanwhile
   * shows nowhere: it goes, now that this device has seen the deletion.
   */
  dropLostParts() {
    if (this.stopped) return
    if (core(() => this.replica.drop_lost_book_parts(Date.now())) > 0) {
      this.thumbs.clear()
      this.changed()
    }
  }

  quote(id) {
    const quote = id && this.replica.quote(id)
    return quote ? JSON.parse(quote) : null
  }

  /** The quotes kept out of a book, in the order they were written down. */
  quotesOf(book) {
    return JSON.parse(this.replica.quotes_of(book))
  }

  /** Every quote, the latest first; with `text`, those a search finds. */
  quotes(text = '') {
    return JSON.parse(this.replica.quotes(text))
  }

  /** The quotes that are in the bin on their own. */
  quoteBin() {
    return JSON.parse(this.replica.quote_bin())
  }

  /** Writes a quote: a new one out of `book` without `id`, else that one changed. */
  saveQuote(id, book, text, page) {
    const saved = core(() => this.replica.save_quote(id || '', book, text, page, Date.now()))
    this.changed()
    return saved
  }

  trashQuote(id) {
    this.replica.trash_quote(id, Date.now())
    this.changed()
  }

  restoreQuote(id) {
    this.replica.restore_quote(id, Date.now())
    this.changed()
  }

  /** A book's cover as an address a page can show; nothing when it has none. */
  cover(book) {
    if (!book.cover) return null
    if (!this.covers.has(book.cover)) {
      // One cover a book: the one it had before is not asked for again.
      for (const name of this.covers.keys()) if (name.split('.')[0] === book.cover.split('.')[0]) this.covers.delete(name)
      this.covers.set(book.cover, this.replica.book_cover(book.id) || null)
    }
    return this.covers.get(book.cover)
  }

  /** Gives a book a cover; `bytes` is what `coverOf` made. */
  setCover(id, bytes) {
    core(() => this.replica.set_book_cover(id, bytes, Date.now()))
    this.changed()
  }

  removeCover(id) {
    this.replica.remove_book_cover(id, Date.now())
    this.changed()
  }

  /**
   * Asks Open Library for what was typed, an ISBN or some words of a
   * title: `[{ title, authors, publisher, year, pages, isbn, language, genres,
   * coverUrl, known }]`, `known` being the id of a book here that is the same one.
   * Fails with the reason in words.
   */
  async lookUp(typed) {
    // One question for some words; two for an ISBN, the second for the language of that edition.
    const requests = JSON.parse(core(() => book_lookup_requests(typed)))
    // Open Library is told what was typed and no more: no cookie, and not the page this came from.
    const answers = await Promise.all(requests.map(async (request) => {
      try {
        const response = await fetch(request.url, { credentials: 'omit', referrerPolicy: 'no-referrer', cache: 'no-store' })
        return { status: response.status, body: await response.text() }
      } catch {
        return { status: 0, body: '' }
      }
    }))
    return JSON.parse(core(() => this.replica.read_book_lookup(JSON.stringify(answers))))
  }

  /** Fetches the cover Open Library has for a book it found, made small; nothing when it cannot be had. */
  async fetchCover(url) {
    if (!url.startsWith(COVERS)) return null
    try {
      const response = await fetch(url, { credentials: 'omit', referrerPolicy: 'no-referrer' })
      if (!response.ok) return null
      return await coverOf(await response.blob())
    } catch {
      return null
    }
  }

  bookImportSummary(file) {
    return JSON.parse(this.replica.book_import_summary(file))
  }

  missingImportedCovers() {
    return JSON.parse(this.replica.missing_imported_covers())
  }

  /** One queue for the session. Closing Settings leaves it running. */
  async findCovers(ids = this.missingImportedCovers()) {
    if (this.coverRun || this.stopped || !ids.length) return
    this.coverRun = new AbortController()
    const { signal } = this.coverRun
    let checked = 0
    let saved = 0
    let failures = 0
    let consecutive = 0
    let reason = ''
    const report = () => {
      this.coverProgress = `${checked} of ${ids.length} checked · ${saved} saved` +
        (failures ? ` · ${failures} failed` : '') + (reason ? `. ${reason}` : '')
      this.emit('coverprogress')
    }
    report()
    for (const id of ids) {
      try {
        if (await this.findCover(id, signal)) saved++
        consecutive = 0
      } catch (error) {
        if (signal.aborted) break
        failures++
        consecutive++
        if (error.status === 429 || consecutive >= 3) {
          reason = 'Open Library is unavailable. Try again later.'
        }
      }
      if (signal.aborted) break
      checked++
      if (reason) break
      report()
    }
    if (signal.aborted) reason = 'Stopped.'
    this.coverRun = null
    report()
  }

  async findCover(id, signal) {
    const request = async (url, image = false) => {
      const response = await fetch(url, {
        credentials: 'omit', referrerPolicy: 'no-referrer',
        signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
      })
      if (image && response.status === 404) return null
      if (!response.ok) throw Object.assign(new Error('Open Library request failed'), { status: response.status })
      return image ? coverOf(await response.blob()) : response.text()
    }
    for (const byTitle of [false, true]) {
      if (!this.replica.imported_cover_query(id, byTitle)) continue
      // At most one search per second, including fallbacks and retries.
      const delay = this.nextCoverSearch - Date.now()
      if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay))
      if (signal.aborted || this.stopped) return false
      const query = this.replica.imported_cover_query(id, byTitle)
      if (!query) continue
      this.nextCoverSearch = Date.now() + 1100
      const body = await request(query)
      if (signal.aborted || this.stopped) return false
      const url = this.replica.imported_cover_url(id, query, body)
      if (!url?.startsWith(COVERS)) continue
      const picture = await request(url, true)
      if (signal.aborted || this.stopped) return false
      if (!picture) continue
      if (this.replica.save_imported_cover(id, query, picture, Date.now())) {
        this.changed()
        return true
      }
    }
    return false
  }

  importBooks(file, findCovers = false) {
    const ids = JSON.parse(core(() => this.replica.import_book_ids(file, Date.now())))
    if (ids.length) this.changed()
    if (findCovers) this.findCovers(ids)
    return ids.length
  }

  /** Every book that is not in the bin, as JSON. Nothing in it is encrypted. */
  exportJson() {
    return this.replica.export_books_json()
  }
}
