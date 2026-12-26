// The recipes on this device: the same replica and sync as the notes app
// (notes.js), with what the core knows about recipes on top. A recipe can
// be read from a photo, a text or a page on the web, straight
// from this browser, with the account's own key and only when the user
// asks: the core writes the question and reads the answer. Which models
// there are to read it is asked of the providers the same way.

import {
  FileUpload, book_photo_limit, book_query_depth, book_thumb_limit, book_thumb_side, describe_recipe_query, read_recipe_scan,
  recipe_scan_limits,
} from '../core/mysync_core.js'
import { core } from '../api.js'
import { Files } from '../files/files.js'
import { small } from '../picture.js'
import { Synced } from '../sync.js'

/** The orders a list of recipes can be in, as the core names them and as the screen does. */
export const SORTS = [['title', 'Title'], ['added', 'Date added'], ['time', 'Time it takes'], ['calories', 'Calories']]

/** What a recipe can be read from, as the core names it. */
export const SOURCES = ['paper', 'dish', 'text', 'link']

/** How deep a search of the recipes goes at most: the same as one of the books. */
export const recipeQueryDepth = () => book_query_depth()

/** What a search of the recipes says in words, and whether it says anything yet: `{ description, blank }`. */
export function describeRecipeQuery(query) {
  return JSON.parse(describe_recipe_query(JSON.stringify(query)))
}

/**
 * What is read at once at most: `{ side, bytes, pictures, text }`, the
 * longer side of a picture in pixels and what it may weigh, how many
 * pictures, and how many letters of text.
 */
export const scanLimits = () => JSON.parse(recipe_scan_limits())

/** The kinds of picture a photo of a recipe can be, as the core has them. */
const PHOTO_KINDS = /^image\/(jpeg|png|webp|gif|heic|heif|avif)$/
/** How much of a photo is sealed and sent at a time: a chunk, as a file's. */
const CHUNK = 4 * 1024 * 1024
/** How long an answer is waited for: reading takes a while, and a page that is fetched longer. */
const PATIENCE = 5 * 60 * 1000
/** How long a provider's list of models is waited for. */
const LIST_PATIENCE = 30 * 1000

/** The small picture of a photo, the one a grid shows. */
const thumbOf = (picture) => small(picture, book_thumb_side(), book_thumb_limit(), 'a grid')

export class Recipes extends Synced {
  constructor(options) {
    super(options)
    /** The small pictures of the photos shown so far, by photo. A photo is never changed. */
    this.thumbs = new Map()
    /** What sends, fetches and removes a photo's chunks: the same as a file's. */
    this.chunks = new Files(this)
  }

  /**
   * The account's settings for recipes, the same on every device:
   * `{ language, model, modelAvailable, hasKey, keyEnding }`. The key
   * itself stays in the core.
   */
  settings() {
    return JSON.parse(this.replica.recipe_settings())
  }

  /** The language every recipe that is read is written down in. */
  setLanguage(language) {
    core(() => this.replica.set_recipe_language(language, Date.now()))
    this.changed()
  }

  /**
   * The models a recipe can be read by, grouped by provider:
   * `[{ id, name }]`, those each provider last said it has.
   */
  models() {
    return JSON.parse(this.replica.recipe_models())
  }

  /** The model to begin with of a provider: "openai" or "anthropic". */
  defaultModel(provider) {
    return this.replica.default_recipe_model(provider === 'openai')
  }

  /** What a model is called, whether or not it is still there. */
  modelName(id) {
    return this.replica.recipe_model_name(id) || 'The model'
  }

  /**
   * Asks each provider there is a key for which models it has now, with
   * that key and nothing else. The list is kept on this device; where a
   * provider gives none, the one from before stays, and nothing is said.
   */
  async refreshModels() {
    const requests = JSON.parse(this.replica.recipe_model_requests())
    await Promise.all(requests.map(async (request) => {
      const answer = await this.ask(request, null, LIST_PATIENCE).catch(() => null)
      if (!answer || this.stopped) return
      if (!this.replica.take_recipe_models(JSON.stringify(request), JSON.stringify(answer), Date.now())) return
      // Nothing of it is for the server: no sync follows.
      this.persist()
      this.emit('change')
    }))
  }

  /** The model that reads: the id of one of `models()`. */
  setModel(model) {
    core(() => this.replica.set_recipe_model(model, Date.now()))
    this.changed()
  }

  /** Keeps the key recipes are read with, for every device of the account; an empty one forgets it. */
  setKey(key) {
    core(() => this.replica.set_recipe_key(key, Date.now()))
    this.changed()
    // Another key may have other models.
    if (key.trim()) this.refreshModels()
  }

  recipe(id) {
    const recipe = id && this.replica.recipe(id)
    return recipe ? JSON.parse(recipe) : null
  }

  /**
   * The recipes that are not in the bin and fit `listing`, in its order:
   * `{ tag, text, query, sort, descending }`, each of them optional.
   * `query` is a search as the form in query.js makes one, and `sort` one
   * of `SORTS`.
   */
  list(listing) {
    return JSON.parse(core(() => this.replica.list_recipes(JSON.stringify(listing))))
  }

  bin() {
    return JSON.parse(this.replica.recipe_bin())
  }

  /** How many there are: `{ recipes, photos, binned }`. */
  counts() {
    return JSON.parse(this.replica.recipe_counts())
  }

  /** The tags the recipes carry, by name: `[{ tag, count }]`. */
  tags() {
    return JSON.parse(this.replica.recipe_tags())
  }

  /**
   * The saved searches, by name: `[{ id, name, query, description, count,
   * sort, descending }]`. One whose search this version cannot read is
   * left out, rather than shown as a view of every recipe.
   */
  views() {
    return JSON.parse(this.replica.recipe_views()).filter((view) => view.query)
  }

  /**
   * Saves a search under a name, with the order its recipes are shown in:
   * `view` is `{ name, query, sort, descending }`. A new view, without
   * `id`, needs a name and a search; of one that is there, what `view`
   * leaves out stays as it is now. Says which view it is.
   */
  saveView(id, view) {
    const saved = core(() => this.replica.save_recipe_view(id || '', JSON.stringify(view), Date.now()))
    this.changed()
    return saved
  }

  /** Deletes a view for good; the recipes it shows are not touched. */
  deleteView(id) {
    core(() => this.replica.delete_recipe_view(id, Date.now()))
    this.changed()
  }

  /**
   * Writes a recipe, a new one without `id`; `typed` is `{ title, source,
   * servings, prepMinutes, cookMinutes, ingredients, steps, notes, tags,
   * nutrition, origin, untouched }`. The fields `untouched` names stay as
   * they are: those the form left as it found them, which another device
   * may have changed since. Says which recipe it is.
   */
  saveRecipe(id, typed) {
    const saved = core(() => this.replica.save_recipe(id || '', JSON.stringify(typed), Date.now()))
    this.changed()
    return saved
  }

  /** A recipe's ingredients with their amounts for so many servings. */
  ingredientsFor(id, servings) {
    return JSON.parse(core(() => this.replica.recipe_ingredients(id, servings)))
  }

  /** Says which of a recipe's photos is shown for it. */
  setPicture(id, photo) {
    core(() => this.replica.set_recipe_picture(id, photo, Date.now()))
    this.changed()
  }

  trashRecipe(id) {
    core(() => this.replica.trash_recipe(id, Date.now()))
    this.changed()
  }

  restoreRecipe(id) {
    core(() => this.replica.restore_recipe(id, Date.now()))
    this.changed()
  }

  /** Deletes what is in the bin for good. Returns how many recipes went. */
  emptyBin() {
    const photos = this.bin().flatMap((recipe) => this.photosOf(recipe.id)).map((photo) => this.photoManifest(photo.id))
    const gone = core(() => this.replica.empty_recipe_bin(Date.now()))
    this.thumbs.clear()
    this.changed()
    for (const manifest of photos) this.forgetPhoto(manifest)
    return gone
  }

  /**
   * The photos kept with a recipe, in the order they were added:
   * `[{ id, recipe, recipeTitle, role, mime, size, createdAt, unsent }]`.
   * `role` is "page" for what the recipe was read from, "dish" for the rest.
   */
  photosOf(recipe) {
    return JSON.parse(this.replica.recipe_photos_of(recipe))
  }

  /** Every photo of a recipe that is not in the bin, the newest first. */
  photos() {
    return JSON.parse(this.replica.recipe_photos())
  }

  /** The small picture of a photo as an address a page can show. It is on this device with the photo's entry. */
  thumb(id) {
    if (!id) return null
    if (!this.thumbs.has(id)) this.thumbs.set(id, this.replica.recipe_photo_thumb(id) || null)
    return this.thumbs.get(id)
  }

  /** Where a photo's chunks are, with its key: not to leave this page. */
  photoManifest(id) {
    return JSON.parse(core(() => this.replica.recipe_photo_manifest(id)))
  }

  /**
   * Keeps a photo with a recipe, as it was taken: `file` is a File or a
   * Blob, `role` "page" for what the recipe was read from and "dish" for
   * anything else. Its bytes are sealed and sent to the server chunk by
   * chunk, which needs the server; `progress` is told how many bytes went.
   * Says which photo it is.
   */
  async addPhoto(recipe, file, role = 'dish', progress = () => {}) {
    if (this.stopped) throw Error('Session ended')
    if (!PHOTO_KINDS.test(file.type) || !file.size) throw Error('A photo is a JPEG, PNG, WebP, GIF, HEIC or AVIF picture.')
    if (file.size > book_photo_limit()) throw Error(`A photo takes ${Math.round(book_photo_limit() / 1024 / 1024)} MB at most.`)
    const thumb = await thumbOf(file)
    // Before anything is sent: a recipe that is gone keeps no photo.
    if (!this.recipe(recipe)) throw Error('The recipe is no longer there.')
    const upload = new FileUpload(BigInt(file.size), file.type)
    // What is sent is written down first, and stored: chunks that end up
    // with no photo (the server is full, the connection drops, the recipe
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
      const id = core(() => this.replica.add_recipe_photo(recipe, upload.manifest(), thumb, role, Date.now()))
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
        this.removeDeletedPhotos()
      }
    }
  }

  /**
   * A photo itself: fetched from the server chunk by chunk and opened
   * here. What was fetched is kept, sealed, so that the photo shows again
   * without the server, where this browser has room for it. Gives
   * `{ picture, kept }`, a Blob and whether it is here for offline;
   * `signal` gives the fetching up.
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
    core(() => this.replica.delete_recipe_photo(id, Date.now()))
    this.thumbs.delete(id)
    this.changed()
    this.forgetPhoto(manifest)
  }

  /** Drops what this browser kept of a photo that is deleted. */
  forgetPhoto(manifest) {
    if (globalThis.caches) this.chunks.removeOffline(manifest).catch(() => {})
  }

  /**
   * Has the server remove what it keeps of the photos deleted for good:
   * only a device can say which chunks those are, and only once the
   * server has taken the deletions. Asked after a sync that left nothing
   * to fetch.
   */
  async removeDeletedPhotos() {
    const waiting = () => JSON.parse(this.replica.file_removals()).length
    const before = waiting()
    await this.chunks.removeDeleted()
    // Room was made on the server: what waited for it is sent again at once.
    if (!this.stopped && waiting() < before && this.replica.unsent() > 0) this.syncSoon(0)
  }

  /**
   * For when the server answered a sync and would not take it, as it does
   * when the account is full: what an upload that stopped left there may
   * be what fills it, so the server is asked to remove it now.
   */
  reclaimAfterRefusal() {
    if (this.stopped) return
    if (Number.isFinite(this.chunks.removeAfter)) this.chunks.removeAfter = 0
    return this.removeDeletedPhotos()
  }

  /**
   * For after a sync that left nothing to fetch. A photo that was added
   * here to a recipe another device deleted for good meanwhile shows
   * nowhere: it goes, now that this device has seen the deletion. Then the
   * server is asked to remove what it keeps of deleted photos.
   */
  tidyAfterSync() {
    if (this.stopped) return
    if (core(() => this.replica.drop_lost_recipe_parts(Date.now())) > 0) {
      this.thumbs.clear()
      this.changed()
    }
    return this.removeDeletedPhotos()
  }

  /**
   * Has a recipe read: `source` is "paper" (photos of its pages, in
   * `pictures`), "dish" (a photo of what was cooked), "text" (in `text`)
   * or "link" (the address of a page, in `text`). With pictures, `text` is
   * a word about them, if there is one. The pictures are Files or Blobs,
   * and are made small enough to read first; the photos themselves are
   * not changed.
   *
   * What is handed over goes from this browser to the selected provider, with the
   * account's key, and nowhere else: no cookie goes with it, and not the
   * page this came from. Gives `{ typed, unclear, model }`: what goes into
   * the form, what could not be read for certain, and the model that read
   * it. Fails with the reason in words; `signal` gives it up.
   */
  async scan({ source, text = '', pictures = [] }, signal) {
    const model = this.settings().model
    const limits = scanLimits()
    if (pictures.length > limits.pictures) throw Error(`${limits.pictures} photos are read at once at most.`)
    const readable = []
    for (const picture of pictures) readable.push(await small(picture, limits.side, limits.bytes, 'reading'))
    const bytes = new Uint8Array(readable.reduce((sum, each) => sum + each.length, 0))
    let at = 0
    for (const each of readable) {
      bytes.set(each, at)
      at += each.length
    }
    const mimes = readable.map(() => 'image/jpeg').join(',')
    if (signal?.aborted) throw signal.reason
    if (model !== this.settings().model) throw Error('The model changed while preparing the photos. Check the provider and try again.')
    let request = core(() => this.replica.scan_recipe_request(source, text, mimes, bytes, new Uint32Array(readable.map((each) => each.length))))
    // A page that is fetched may take more than one answer: each says what to send next.
    for (;;) {
      const answer = await this.ask(JSON.parse(request), signal)
      const step = JSON.parse(core(() => read_recipe_scan(request, JSON.stringify(answer))))
      if (step.done) return step.done
      request = JSON.stringify(step.more)
    }
  }

  /**
   * Carries a question to the model's provider and brings the answer
   * back: `{ status, body }`, the status 0 when it could not be reached.
   * Giving up is not an answer: that fails. The question holds the key
   * and what is to be read, if anything, and goes to the address the core
   * wrote and nowhere else: a redirect is not followed, it is no answer
   * either.
   */
  async ask(request, signal, wait = PATIENCE) {
    const patience = AbortSignal.timeout(wait)
    try {
      const response = await fetch(request.url, {
        method: request.body === undefined ? 'GET' : 'POST',
        headers: Object.fromEntries(request.headers.map(({ name, value }) => [name, value])),
        body: request.body,
        credentials: 'omit',
        referrerPolicy: 'no-referrer',
        cache: 'no-store',
        redirect: 'error',
        signal: signal ? AbortSignal.any([signal, patience]) : patience,
      })
      return { status: response.status, body: await response.text() }
    } catch (error) {
      if (signal?.aborted) throw error
      if (patience.aborted) throw Error('The model took too long to answer. Try again.')
      return { status: 0, body: '' }
    }
  }

  /** Every recipe that is not in the bin, as JSON. Nothing in it is encrypted; the key is not in it. */
  exportJson() {
    return this.replica.export_recipes_json()
  }
}
