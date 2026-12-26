import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { h } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { createQueryBuilder } from '../query.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { loadRecipeOrders, saveRecipeOrders, saveSession, setUnsent } from '../storage.js'
import { claimTab, releaseTab } from '../tab.js'
import { updateNotice } from '../update.js'
import { Recipes, SORTS, describeRecipeQuery, recipeQueryDepth, scanLimits } from './recipes.js'

function showSignIn(last, notice = '') {
  show(signInForm({
    here: 'recipes',
    title: 'myrecipes',
    intro: 'Your recipes, kept in your mysync account. Sign in with the same server, username and password as for your notes.',
    last,
    notice,
    async enter(server, username, password, code) {
      const session = await signIn(server, username, password, code)
      saveSession(session)
      await openRecipes(session)
    },
  }))
}

/** "3.4 MB", "640 KB". */
const weight = (bytes) => (bytes >= 1024 * 1024 ? `${(bytes / 1024 / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`)
/** What a photo is called as a file: the end of its name says what kind it is. */
const photoEnding = (mime) => ({ 'image/jpeg': 'jpg' })[mime] || mime.split('/')[1] || 'jpg'
const howMany = (n, one = 'recipe', many = `${one}s`) => `${n} ${n === 1 ? one : many}`
/** "25 min", "1 h 10 min". */
const minutes = (n) => (n >= 60 ? `${Math.floor(n / 60)} h${n % 60 ? ` ${n % 60} min` : ''}` : `${n} min`)
const splitTags = (text) => text.split(/[\s,]+/).filter(Boolean)
const splitSteps = (text) => text.split(/\n+/).map((step) => step.trim()).filter(Boolean)
/**
 * A recipe's source as the address of a page, when it is one that can be
 * followed; nothing otherwise. The source is free text, and what was read
 * from a photo too: what merely looks like an address stays text.
 */
const linkOf = (text) => {
  if (!/^https?:\/\/\S+$/i.test(text)) return null
  try {
    const url = new URL(text)
    return ['http:', 'https:'].includes(url.protocol) && url.hostname ? url : null
  } catch {
    return null
  }
}
/** Where a recipe came from, in words; nothing for one that was typed in. */
const ORIGINS = {
  paper: 'Read from a photo of the recipe',
  dish: 'Suggested from a photo of the dish',
  text: 'Read from text',
  link: 'Read from a web page',
}
/** What a form of a recipe holds, as the core names each and as a sentence does. */
const RECIPE_FIELDS = [
  ['title', 'the title'], ['source', 'the source'], ['servings', 'the servings'], ['prepMinutes', 'the time to prepare'], ['cookMinutes', 'the time to cook'],
  ['ingredients', 'the ingredients'], ['steps', 'the steps'], ['notes', 'the notes'], ['tags', 'the tags'], ['nutrition', 'the nutrition'],
]
const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null)
/** What to say when a form and another device changed the same things; `what` names them. */
const changedElsewhere = (what) =>
  `Changed on another device while this form was open: ${what.join(', ')}. Save again to keep what is here, or close the form to keep what is there.`

/** What a line of a search can look at, as the core names it and as the screen does. */
const FIELDS = [
  ['any', 'Anywhere'], ['title', 'Title'], ['ingredient', 'Ingredient'], ['steps', 'Steps'], ['tag', 'Tag'], ['source', 'Source'], ['notes', 'Notes'],
  ['origin', 'Came from'], ['time', 'Minutes'], ['servings', 'Servings'], ['calories', 'Calories'], ['photos', 'Photos'],
]
/** The fields that compare a number, each with what the number is. */
const COUNTS = { time: 'Minutes it takes', servings: 'Number of servings', calories: 'kcal a serving', photos: 'Number of photos' }
const CAME_FROM = [['paper', 'A photo of the recipe'], ['dish', 'A photo of the dish'], ['text', 'Text'], ['link', 'A web page'], ['typed', 'Typed in']]
const BY_TITLE = { sort: 'title', descending: false }
const providerOf = (model) => model.startsWith('gpt-') ? 'openai' : 'anthropic'
/** What a recipe is read from, as the core names each, and what the form says of it. */
const KINDS = [
  ['paper', 'A recipe on paper', 'Photos of its pages, in their order: handwritten, printed, a page of a book.'],
  ['dish', 'A finished dish', 'Use a photo of the finished dish to get a suggested recipe you can adjust.'],
  ['text', 'Text', 'A recipe as text, from anywhere: a message, a page, your own words.'],
  ['link', 'A link', 'Enter a public recipe URL. If the page cannot be read, paste its text instead.'],
]

async function openRecipes(session) {
  const { records, model: recipes } = await openStored(Recipes, session, 'myrecipes', 'recipes')

  /**
   * What the pane lists: 'all', a tag (`{ tag }`), a saved search
   * (`{ saved }`, its id), 'search' (one that is being put together),
   * 'photos' or 'bin'.
   */
  let view = 'all'
  /** While the search of the saved view that is listed is being changed: the view as the form found it. */
  let changing = null
  /** The order each list was last put in, by `place()`; a saved view keeps its own. */
  let orders = loadRecipeOrders()
  /** The order of a search that is not saved yet. */
  let searchOrder = BY_TITLE
  /** The id of the recipe the pane shows in place of the list, if one is open. */
  let openId = null
  /** How many the open recipe's ingredients are shown for, when that is not as written. */
  let scaledTo = null
  /** While a recipe is being written: `{ dialog, changed, close }`. */
  let editing = null
  /** While a recipe is being read: `{ dialog, close }`. */
  let reading = null
  /** How many photos are on their way to the server: they are lost if the page is left. */
  let sending = 0
  /** While a photo is looked at: `{ refresh, close }`. */
  let viewer = null
  /** The settings while they are open: `{ dialog, refresh }`. */
  let settingsShown = null
  recipes.hasDraft = () => (editing?.changed?.() ?? false) || !!reading?.busy?.() || sending > 0
  // A recipe that is being typed and not yet saved counts as unsent too, so
  // that signing out elsewhere on the site warns about it.
  const tellUnsent = () => setUnsent('myrecipes', recipes.unsent + (recipes.hasDraft() ? 1 : 0))

  const status = statusButton(recipes)
  const views = h('ul.views')
  const toast = h('div.toast.hidden', { role: 'status' })
  const heading = h('h2')
  const upButton = h('button.up', { type: 'button', onclick: () => closeRecipe() })
  const addButton = h('button.primary', { type: 'button', onclick: () => addRecipe() }, 'Add a recipe')
  const editButton = h('button', { type: 'button', onclick: () => edit(openId) }, 'Edit')
  const deleteButton = h('button.danger', { type: 'button', onclick: () => trash(openId) }, 'Delete')
  const emptyBinButton = h('button.danger', { type: 'button', onclick: () => emptyBin() }, 'Empty bin')
  const find = h('input.find', { type: 'search', name: 'find', placeholder: 'Search title, ingredients, steps, tags, notes', 'aria-label': 'Search', autocomplete: 'off', oninput: () => renderList() })
  const sortSelect = h('select', { name: 'sort', 'aria-label': 'Order', onchange: () => setOrder({ ...order(), sort: sortSelect.value }) },
    SORTS.map(([sort, name]) => h('option', { value: sort }, name)))
  const sortWay = h('button.way', { type: 'button', onclick: () => setOrder({ ...order(), descending: !order().descending }) })
  const tools = h('div.tools', {}, find, sortSelect, sortWay)
  const items = h('ul.recipes')

  // The search: the same form as the notes have, over what a recipe has.
  const builder = createQueryBuilder({
    fields: FIELDS,
    counts: COUNTS,
    choices: {
      tag: { label: 'Tag', choose: 'Choose a tag…', none: 'No tags yet', options: () => recipes.tags().map(({ tag }) => [tag, `#${tag}`]) },
      origin: { label: 'Came from', choose: 'Choose where from…', none: 'Nowhere', options: () => CAME_FROM },
    },
    things: 'recipes',
    depth: recipeQueryDepth(),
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

  // The open recipe.
  const info = h('div.info')
  const body = h('div.more')
  // The photos kept with the recipe: small ones in a grid, each opening the photo itself.
  const photoGrid = h('ul.photos')
  const photoMessage = h('p.message', { role: 'status' })
  const photoPicker = h('input', { type: 'file', name: 'photos', accept: 'image/*', multiple: true, hidden: true, 'aria-label': 'Photos to add', onchange: () => {
    const files = [...photoPicker.files]
    photoPicker.value = ''
    if (files.length) addPhotos(openId, files, 'dish')
  } })
  const photoBar = h('div.photobar', {}, h('button', { type: 'button', onclick: () => photoPicker.click() }, 'Add photos…'), photoPicker, photoMessage)
  const detail = h('div.recipe', {}, info, body, h('h3', {}, 'Photos'), photoGrid, photoBar)

  const pane = h('main.pane', {},
    h('header.bar', {},
      h('button.back', { type: 'button', 'aria-label': 'Back to the lists', onclick: () => { shell.dataset.open = 'list' } }, '‹ Lists'),
      upButton,
      heading,
      h('span.spacer'),
      addButton,
      editButton,
      deleteButton,
      emptyBinButton,
    ),
    h('div.sheet', {}, searchBox, savedLine, tools, items, detail),
  )
  const shell = h('div.shell', { 'data-open': 'note' },
    h('aside.sidebar', {},
      updateNotice('myrecipes', async () => { editing?.close(); await recipes.writes }),
      views,
      appMenu('recipes'),
      h('footer.bar', {}, status, h('span.spacer'), h('button.link', { type: 'button', onclick: () => showSettings() }, 'Settings')),
    ),
    pane,
    toast,
  )

  const sameView = (a, b) => JSON.stringify(a) === JSON.stringify(b)
  /** The saved view that is listed, if one is. */
  const savedView = () => (view?.saved ? recipes.views().find(({ id }) => id === view.saved) : null)
  /** Whether the pane shows the form a search is put together in. */
  const searching = () => view === 'search' || !!changing
  const viewName = () =>
    view === 'photos' ? 'Photos'
      : view === 'bin' ? 'Bin'
      : view === 'search' ? 'Search'
      : view === 'all' ? 'All recipes'
      : 'tag' in view ? `#${view.tag}`
      : savedView()?.name || 'View'

  /** What the order of the listed recipes is remembered under. */
  const place = () => (view?.tag ? 'tag' : 'all')
  /** The order the listed recipes are in: `{ sort, descending }`. */
  function order() {
    if (view === 'search') return searchOrder
    if (view?.saved) {
      const saved = savedView()
      return saved ? { sort: saved.sort, descending: saved.descending } : BY_TITLE
    }
    return orders[place()] || BY_TITLE
  }

  /** Puts the listed recipes in another order. A saved view keeps it with its search, on every device. */
  function setOrder(next) {
    if (view === 'search') searchOrder = next
    else if (view?.saved) {
      // Only the order is said: the view's name and search stay as they are now.
      if (savedView()) attempt(() => recipes.saveView(view.saved, next))
      return
    } else {
      orders = { ...orders, [place()]: next }
      saveRecipeOrders(orders)
    }
    renderList()
  }

  function renderViews() {
    const counts = recipes.counts()
    const entry = (target, name, count) =>
      h('li', { class: sameView(view, target) ? 'selected' : '' },
        h('button', { type: 'button', onclick: () => open(target) }, h('span.name', {}, name), h('span.count', {}, count || '')))
    const tags = recipes.tags()
    const saved = recipes.views()
    views.replaceChildren(
      entry('all', 'All recipes', counts.recipes),
      entry('photos', 'Photos', counts.photos),
      entry('search', 'Search', ''),
      ...(saved.length ? [h('li.label', {}, 'Views')] : []),
      ...saved.map(({ id, name, count }) => entry({ saved: id }, name, count)),
      ...(tags.length ? [h('li.label', {}, 'Tags')] : []),
      ...tags.map(({ tag, count }) => entry({ tag }, `#${tag}`, count)),
      ...(counts.binned ? [entry('bin', 'Bin', counts.binned)] : []),
    )
  }

  /** The picture shown for a recipe, or its first letter where it has none. */
  function pictureOf(recipe) {
    const url = recipes.thumb(recipe.picture)
    return url
      ? h('img.picture', { src: url, alt: '', loading: 'lazy' })
      : h('span.picture.none', { 'aria-hidden': 'true' }, (recipe.title.match(/[\p{L}\p{N}]/u)?.[0] || '?').toUpperCase())
  }

  /** What is said of a recipe in a line: how long it takes, how many it feeds, what a serving holds. */
  function factsOf(recipe) {
    return [
      recipe.totalMinutes && minutes(recipe.totalMinutes),
      recipe.servings && howMany(recipe.servings, 'serving'),
      recipe.nutrition?.kcal && `${recipe.nutrition.kcal} kcal`,
    ].filter(Boolean)
  }

  /** One recipe in a list. */
  function row(recipe) {
    const meta = [...factsOf(recipe), recipe.photos && howMany(recipe.photos, 'photo')].filter(Boolean)
    return h('li', {},
      h('button.what', { type: 'button', onclick: () => openRecipe(recipe.id) },
        pictureOf(recipe),
        h('span.text', {},
          h('span.title', {}, recipe.conflictOf && h('span.badge', {}, 'Conflict copy'), recipe.origin === 'dish' && h('span.badge', {}, 'Suggested'), recipe.title),
          h('span.meta', {}, recipe.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), meta.join(' · ')),
          recipe.tags.length > 0 && h('span.tags', {}, recipe.tags.map((tag) => h('span.tag', {}, `#${tag}`))),
        ),
      ),
    )
  }

  // In place of "nothing here" while the recipes are still on their way to this browser.
  const fetchingText = 'Fetching your recipes…'

  function renderList() {
    const text = find.value
    let rows
    if (view === 'bin') {
      rows = recipes.bin().map((recipe) =>
        h('li.binned', {},
          h('span.what', {}, pictureOf(recipe), h('span.text', {}, h('span.title', {}, recipe.title), h('span.meta', {}, `Deleted ${new Date(recipe.trashedAt).toLocaleDateString()}${recipe.photos ? ` · with ${howMany(recipe.photos, 'photo')}` : ''}`))),
          h('button', { type: 'button', 'aria-label': `Restore: ${recipe.title}`, onclick: () => restore(recipe) }, 'Restore')))
      if (!rows.length) rows.push(h('li.none', {}, 'The bin is empty.'))
    } else if (view === 'photos') {
      const photos = recipes.photos()
      rows = photos.map((photo, at) => photoTile(photo, photos, at, { withRecipe: true }))
      if (!rows.length) rows.push(h('li.none', {}, recipes.fetching ? fetchingText : 'No photos yet. A recipe read from a photo keeps it, and any recipe can be given more.'))
    } else {
      const { sort, descending } = order()
      // What is being put together is what is looked for, also while it changes a saved view.
      const query = searching() ? builder.query : savedView()?.query
      const asked = view === 'search' ? { query } : view?.saved ? { query, text } : { tag: view?.tag || '', text }
      rows = recipes.list({ ...asked, sort, descending }).map((recipe) => row(recipe))
      sortSelect.value = sort
      sortWay.textContent = descending ? '↓' : '↑'
      sortWay.setAttribute('aria-label', descending ? 'Descending: the last first' : 'Ascending: the first first')
      sortWay.title = sortWay.getAttribute('aria-label')
      if (!rows.length) {
        const nothing = searching() ? 'No recipe fits this search.'
          : text.trim() ? 'No recipe with that in it here.'
          : view?.saved ? 'No recipe fits this view.'
          : 'No recipes yet. Add the first one: from a photo, a text, a link, or typed in.'
        rows.push(h('li.none', {}, recipes.fetching ? fetchingText : nothing))
      }
    }
    items.className = view === 'photos' ? 'photos all' : 'recipes'
    items.replaceChildren(...rows)
  }

  /** One line of the ingredients, as it is read. */
  function ingredientRow(line) {
    if (line.heading) return h('li.subhead', {}, line.name)
    const much = [line.amount, line.unit].filter(Boolean).join(' ')
    return h('li', {}, h('span.amount', {}, much), h('span.name', {}, line.name, line.note && h('span.note', {}, `, ${line.note}`)))
  }

  function renderRecipe() {
    const recipe = recipes.recipe(openId)
    if (!recipe) return
    const facts = [
      recipe.prepMinutes && `Prepare ${minutes(recipe.prepMinutes)}`,
      recipe.cookMinutes && `Cook ${minutes(recipe.cookMinutes)}`,
      recipe.prepMinutes && recipe.cookMinutes && `${minutes(recipe.totalMinutes)} in all`,
    ].filter(Boolean)
    const photos = recipes.photosOf(recipe.id)
    const shown = photos.findIndex(({ id }) => id === recipe.picture)
    const url = recipes.thumb(recipe.picture)
    const link = linkOf(recipe.source)
    info.replaceChildren(
      url && shown >= 0
        ? h('button.shown', { type: 'button', 'aria-label': 'Open the photo', title: 'Open the photo', onclick: () => showPhoto(photos.map(({ id }) => id), shown) }, h('img.picture', { src: url, alt: '' }))
        : pictureOf(recipe),
      h('div.text', {},
        recipe.conflictOf && h('p.hint', {}, 'A conflict copy: this recipe was changed on two devices at once and both versions were kept. Keep the right one and delete the other.'),
        h('h3.title', {}, recipe.title),
        recipe.source && h('p.source', {}, 'From ', link ? h('a', { href: link.href, target: '_blank', rel: 'noopener noreferrer' }, link.host.replace(/^www\./, '')) : recipe.source),
        facts.length > 0 && h('p.facts', {}, facts.join(' · ')),
        recipe.tags.length > 0 && h('p.tags', {}, recipe.tags.map((tag) => h('button.tag', { type: 'button', onclick: () => open({ tag }) }, `#${tag}`))),
        (ORIGINS[recipe.origin] || recipe.unsent) && h('p.origin', {}, recipe.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), ORIGINS[recipe.origin] || 'Not yet on the server',
          recipe.origin === 'dish' && ': a guess at how it is made, not the recipe it was cooked from.'),
      ),
    )
    // The ingredients, for as many as the recipe says or as many as are at the table.
    const written = recipe.servings || 1
    const many = scaledTo || written
    const lines = many === written ? recipe.ingredients : attemptValue(() => recipes.ingredientsFor(recipe.id, many), recipe.ingredients)
    const step = (by) => h('button', { type: 'button', disabled: many + by < 1 || many + by > 999, 'aria-label': by < 0 ? 'Fewer' : 'More', title: by < 0 ? 'Fewer' : 'More', onclick: () => { scaledTo = many + by; renderRecipe() } }, by < 0 ? '−' : '+')
    const scale = recipe.ingredients.some((line) => !line.heading && line.amount) && h('div.scale', { role: 'group', 'aria-label': 'Servings' },
      step(-1),
      h('output', {}, recipe.servings ? howMany(many, 'serving') : `× ${many}`),
      step(1),
      many !== written && h('button.link', { type: 'button', onclick: () => { scaledTo = null; renderRecipe() } }, recipe.servings ? `As written (${written})` : 'As written'))
    const nutrition = recipe.nutrition
    const holds = nutrition && [
      nutrition.kcal && `${nutrition.kcal} kcal`, nutrition.protein && `${nutrition.protein} g protein`,
      nutrition.carbs && `${nutrition.carbs} g carbohydrates`, nutrition.fat && `${nutrition.fat} g fat`,
    ].filter(Boolean)
    body.replaceChildren(
      ...(recipe.ingredients.length ? [
        h('div.over', {}, h('h3', {}, 'Ingredients'), scale),
        h('ul.ingredients', {}, lines.map(ingredientRow)),
      ] : []),
      ...(recipe.steps.length ? [h('h3', {}, 'Steps'), h('ol.steps', {}, recipe.steps.map((each) => h('li', {}, each)))] : []),
      ...(holds?.length ? [
        h('h3', {}, 'A serving holds'),
        h('p.nutrition', {}, holds.join(' · '), nutrition.estimated && h('span.hint', {}, ' — an estimate from the ingredients, not a measurement.')),
      ] : []),
      ...(recipe.notes ? [h('h3', {}, 'Notes'), h('p.remarks', {}, recipe.notes)] : []),
    )
    photoGrid.replaceChildren(...photos.map((photo, at) => photoTile(photo, photos, at)))
  }

  function renderPane() {
    const recipe = openId && recipes.recipe(openId)
    // Deleted for good, here or on another device: back to the list.
    if (openId && (!recipe || recipe.trashedAt)) openId = null
    const open = !!openId
    heading.textContent = open ? recipe.title : viewName()
    upButton.textContent = `‹ ${viewName()}`
    upButton.classList.toggle('hidden', !open)
    pane.classList.toggle('reading', open)
    addButton.classList.toggle('hidden', open || view === 'bin' || view === 'photos')
    editButton.classList.toggle('hidden', !open)
    deleteButton.classList.toggle('hidden', !open)
    emptyBinButton.classList.toggle('hidden', open || view !== 'bin')
    tools.classList.toggle('hidden', open || view === 'bin' || view === 'photos')
    // The form of a search has its own words to look for.
    find.classList.toggle('hidden', view === 'search')
    searchBox.classList.toggle('hidden', open || !searching())
    savedLine.classList.toggle('hidden', open || !view?.saved || !!changing)
    if (!open && view?.saved) savedWords.textContent = savedView()?.description || 'This search cannot be read.'
    if (!open && searching()) renderSearch()
    items.classList.toggle('hidden', open)
    detail.classList.toggle('hidden', !open)
    if (open) renderRecipe()
    else renderList()
  }

  function render() {
    // A tag no recipe carries any more, a view deleted on another device, an emptied bin: back to all recipes.
    if (view?.tag && !recipes.tags().some(({ tag }) => tag === view.tag)) view = 'all'
    if (view?.saved && !savedView()) {
      view = 'all'
      changing = null
    }
    if (view === 'bin' && !recipes.counts().binned) view = 'all'
    renderViews()
    renderPane()
    viewer?.refresh()
    if (settingsShown?.dialog.isConnected) settingsShown.refresh()
    if (reading?.dialog.isConnected) reading.refresh()
  }

  /**
   * A photo in a grid: its small picture, which opens the photo itself
   * among `photos`. With `withRecipe`, the recipe it is of is named
   * below, and that leads to the recipe.
   */
  function photoTile(photo, photos, at, { withRecipe = false } = {}) {
    const url = recipes.thumb(photo.id)
    const what = withRecipe ? `Photo of ${photo.recipeTitle}` : `Photo ${at + 1} of ${photos.length}`
    return h('li', {},
      h('button.thumb', { type: 'button', 'aria-label': what, title: what, onclick: () => showPhoto(photos.map(({ id }) => id), at) },
        url ? h('img', { src: url, alt: '', loading: 'lazy' }) : h('span.none', { 'aria-hidden': 'true' }, '?'),
        photo.role === 'page' && h('span.role', { title: 'The recipe was read from this' }, 'Page'),
        photo.unsent && h('span.unsent', { title: 'Not yet on the server' }, '●')),
      withRecipe && h('button.link.of', { type: 'button', onclick: () => openRecipe(photo.recipe) }, photo.recipeTitle))
  }

  /**
   * Keeps pictures with a recipe: each is sent to the server as it is.
   * `role` is "page" for what the recipe was read from, "dish" for the rest.
   */
  async function addPhotos(recipe, files, role) {
    const failed = []
    photoMessage.textContent = ''
    sending += files.length
    tellUnsent()
    for (const [at, file] of files.entries()) {
      const which = files.length > 1 ? `photo ${at + 1} of ${files.length}` : 'the photo'
      const said = (sent) => { if (openId === recipe) photoMessage.textContent = `Sending ${which}… ${Math.round((sent / file.size) * 100)}%` }
      try {
        said(0)
        await recipes.addPhoto(recipe, file, role, said)
      } catch (error) {
        failed.push(`${file.name || 'A photo'} was not added: ${error?.message || error}`)
      }
      sending -= 1
    }
    tellUnsent()
    if (openId === recipe) photoMessage.textContent = failed.join('\n')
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
    const of = h('button.link.of', { type: 'button', onclick: () => { const { recipe } = photo(); close(); openRecipe(recipe) } })
    const picture = h('img', { alt: '' })
    const note = h('p.hint', { role: 'status' })
    const previous = h('button', { type: 'button', 'aria-label': 'Previous photo', title: 'Previous photo', onclick: () => go(-1) }, '‹')
    const next = h('button', { type: 'button', 'aria-label': 'Next photo', title: 'Next photo', onclick: () => go(1) }, '›')
    const download = h('a.button', {}, 'Download')
    const front = h('button', { type: 'button', title: 'Show this photo for the recipe, in the lists and at its top', onclick: () => { const shown = photo(); attempt(() => recipes.setPicture(shown.recipe, shown.id)) } }, 'Show for the recipe')
    const remove = h('button.danger', { type: 'button', onclick: () => deletePhoto() }, 'Delete')
    /** What is being fetched, and the address the fetched photo is shown from. */
    let request = null
    let url = null
    const all = () => new Map([...recipes.photos(), ...(openId ? recipes.photosOf(openId) : [])].map((each) => [each.id, each]))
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
      title.textContent = `Photo ${at + 1} of ${ids.length}${shown.role === 'page' ? ' · the recipe was read from this' : ''}`
      of.textContent = shown.recipeTitle
      // In the recipe itself there is no need to say whose photo it is.
      of.classList.toggle('hidden', openId === shown.recipe)
      previous.disabled = at === 0
      next.disabled = at === ids.length - 1
      front.classList.toggle('hidden', recipes.recipe(shown.recipe)?.picture === shown.id)
    }
    async function load() {
      drop()
      const shown = photo()
      describe()
      picture.src = recipes.thumb(shown.id) || ''
      picture.classList.add('small')
      download.removeAttribute('href')
      download.classList.add('hidden')
      note.replaceChildren(`Fetching the photo (${weight(shown.size)})…`)
      const mine = (request = new AbortController())
      try {
        const { picture: blob, kept } = await recipes.photo(shown.id, mine.signal)
        if (mine.signal.aborted) return
        // It shows and downloads either way; what is missing is the copy for when there is no network.
        const unkept = kept ? '' : 'This browser has no room to keep the photo for offline: it is fetched again next time.'
        url = URL.createObjectURL(blob)
        download.href = url
        download.download = `${shown.recipeTitle || 'photo'} ${at + 1}.${photoEnding(shown.mime)}`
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
      if (!attempt(() => recipes.deletePhoto(id))) return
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
      h('header.bar', {}, title, of, h('span.spacer'), previous, next, front, download, remove, h('button', { type: 'button', onclick: close }, 'Close')),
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

  function leaveRecipe() {
    openId = null
    scaledTo = null
    photoMessage.textContent = ''
  }

  function open(target) {
    leaveRecipe()
    // Search, chosen again while a search is being put together, leaves it as it is.
    const again = target === 'search' && view === 'search'
    view = target
    changing = null
    find.value = ''
    searchMessage.textContent = ''
    if (target === 'search' && !again) {
      builder.open(null)
      viewNameInput.value = ''
      searchOrder = BY_TITLE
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
    } else open('all')
  }

  function renderSearch() {
    const { description, blank } = describeRecipeQuery(builder.query)
    searchTitle.textContent = changing ? 'Edit view' : 'New search'
    searchWords.textContent = blank ? 'Say what to look for: every line narrows the recipes below.' : description
    saveViewButton.textContent = changing ? 'Save view' : 'Save as view'
    saveViewButton.disabled = !viewNameInput.value.trim() || blank
    deleteViewButton.classList.toggle('hidden', !changing)
  }

  function saveView() {
    searchMessage.textContent = ''
    if (!viewNameInput.value.trim() || describeRecipeQuery(builder.query).blank) return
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
      if (!attempt(() => { saved = recipes.saveView(view.saved, said) }, searchMessage)) return
    } else {
      if (!attempt(() => { saved = recipes.saveView(null, { name, query: builder.query, ...order() }) }, searchMessage)) return
    }
    view = { saved }
    changing = null
    render()
  }

  function deleteView() {
    const saved = savedView()
    if (!saved || !confirm(`Delete the view “${saved.name}”?\n\nThe recipes it shows are not touched.`)) return
    if (!attempt(() => recipes.deleteView(saved.id), searchMessage)) return
    say(`The view “${saved.name}” is deleted.`)
  }

  function openRecipe(id) {
    if (id === openId || !recipes.recipe(id)) return
    leaveRecipe()
    openId = id
    shell.dataset.open = 'note'
    render()
    pane.querySelector('.sheet').scrollTop = 0
  }

  function closeRecipe() {
    leaveRecipe()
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

  /** What something the core may refuse gives, or `otherwise` when it does refuse. */
  function attemptValue(action, otherwise) {
    try {
      return action()
    } catch {
      return otherwise
    }
  }

  function trash(id) {
    const recipe = recipes.recipe(id)
    if (!recipe) return
    leaveRecipe()
    if (attempt(() => recipes.trashRecipe(id))) say(`“${recipe.title}” is in the bin.`, ['Undo', () => attempt(() => recipes.restoreRecipe(id))])
  }

  function restore(recipe) {
    if (attempt(() => recipes.restoreRecipe(recipe.id))) say(`“${recipe.title}” is back among your recipes.`)
  }

  function emptyBin() {
    const n = recipes.bin().length
    if (!n || !confirm(`Delete ${howMany(n)} for good?\n\nA recipe goes with its photos. This cannot be undone.`)) return
    if (attempt(() => recipes.emptyBin())) say(`${howMany(n)} deleted for good.`)
  }

  /**
   * The way to a new recipe: read from photos of it, from a
   * photo of the dish, from text or from a page on the web; or typed in.
   */
  function addRecipe() {
    editing?.close()
    reading?.close()
    const limits = scanLimits()
    const dialog = h('dialog.settings.task.scan')
    /** What is read from: one of `KINDS`. */
    let kind = 'paper'
    /** The photos chosen, in the order they are read in: `[{ file, url }]`. */
    let chosen = []
    /** Cancels an active request. */
    let asking = null
    const forget = () => {
      for (const { url } of chosen) URL.revokeObjectURL(url)
      chosen = []
    }
    const close = () => {
      asking?.abort()
      asking = null
      forget()
      if (reading?.dialog === dialog) reading = null
      dialog.remove()
      tellUnsent()
    }
    const cancel = () => {
      if (asking && !confirm('Stop reading?')) return
      close()
    }
    const about = h('p.hint')
    /** What is missing before anything can be read: a key, or a model that is still there. */
    const needed = h('span')
    const toSettings = h('button.link', { type: 'button', onclick: () => { close(); showSettings() } })
    const notReady = h('p.nokey', {}, needed, toSettings, '.')
    const destination = h('p.hint')
    function refreshReader() {
      const { model, modelAvailable, hasKey } = recipes.settings()
      const openai = providerOf(model) === 'openai'
      needed.textContent = hasKey
        ? `${recipes.modelName(model)} is no longer available. `
        : `Reading a recipe needs your own ${openai ? 'OpenAI' : 'Claude'} API key. `
      toSettings.textContent = hasKey ? 'Choose another model in the settings' : 'Add it in the settings'
      notReady.classList.toggle('hidden', hasKey && modelAvailable)
      const service = openai ? 'OpenAI (api.openai.com)' : 'Anthropic (api.anthropic.com)'
      destination.textContent = `Reading sends this directly to ${service} with your API key. Your mysync server does not receive the request.`
      if (openai && kind === 'link') destination.textContent += ' OpenAI uses web search to open the page.'
    }
    const picker = h('input', { type: 'file', name: 'pictures', accept: 'image/*', multiple: true, hidden: true, 'aria-label': 'Photos to read', onchange: () => {
      const files = [...picker.files]
      picker.value = ''
      message.textContent = ''
      const room = limits.pictures - chosen.length
      if (files.length > room) message.textContent = `${limits.pictures} photos are read at once at most.`
      chosen = [...chosen, ...files.slice(0, Math.max(0, room)).map((file) => ({ file, url: URL.createObjectURL(file) }))]
      showChosen()
    } })
    const choose = h('button', { type: 'button', onclick: () => picker.click() })
    const pages = h('ul.chosen')
    const hint = h('input', { type: 'text', name: 'hint', maxlength: '2000', autocomplete: 'off' })
    const hintLabel = h('span')
    const text = h('textarea', { name: 'text', rows: '10', maxlength: String(limits.text), placeholder: 'Paste the recipe here', 'aria-label': 'The recipe as text' })
    const link = h('input', { type: 'url', name: 'link', maxlength: '250', placeholder: 'https://', 'aria-label': 'The address of the page', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false' })
    const message = h('p.message', { role: 'status' })
    const readButton = h('button.primary', { type: 'submit' }, 'Read it')
    const stopButton = h('button', { type: 'button', onclick: () => stop() }, 'Stop')
    const pictures = h('div.pictures', {}, h('div.row', {}, choose, picker), pages, h('label', {}, hintLabel, hint))
    const kinds = h('div.kinds', { role: 'group', 'aria-label': 'What to read' })
    function showChosen() {
      pages.replaceChildren(...chosen.map((each, at) =>
        h('li', {},
          h('img', { src: each.url, alt: `Photo ${at + 1}` }),
          h('button', { type: 'button', disabled: !!asking, 'aria-label': `Remove photo ${at + 1}`, title: 'Remove', onclick: () => {
            URL.revokeObjectURL(each.url)
            chosen = chosen.filter((other) => other !== each)
            showChosen()
          } }, '×'))))
      choose.textContent = chosen.length ? 'Add more photos…' : kind === 'dish' ? 'Choose or take a photo…' : 'Choose or take photos…'
      choose.disabled = !!asking || chosen.length >= limits.pictures
    }
    function showKind() {
      kinds.replaceChildren(...KINDS.map(([id, name]) =>
        h('button', { type: 'button', 'aria-pressed': String(id === kind), disabled: !!asking, onclick: () => { kind = id; message.textContent = ''; showKind() } }, name)))
      about.textContent = KINDS.find(([id]) => id === kind)[2]
      const photos = kind === 'paper' || kind === 'dish'
      pictures.classList.toggle('hidden', !photos)
      text.classList.toggle('hidden', kind !== 'text')
      link.classList.toggle('hidden', kind !== 'link')
      hintLabel.textContent = kind === 'dish' ? 'What it is, if you know (optional)' : 'Anything to say about it (optional)'
      hint.placeholder = kind === 'dish' ? 'A Thai green curry, with tofu' : 'My aunt’s handwriting; the amounts are in ounces'
      for (const field of [hint, text, link]) field.disabled = !!asking
      readButton.classList.toggle('hidden', !!asking)
      stopButton.classList.toggle('hidden', !asking)
      refreshReader()
      showChosen()
    }
    function stop() {
      asking?.abort()
      asking = null
      message.textContent = ''
      showKind()
      tellUnsent()
    }
    const onsubmit = async (event) => {
      event.preventDefault()
      if (asking) return
      message.textContent = ''
      const photos = kind === 'paper' || kind === 'dish'
      if (photos && !chosen.length) {
        message.textContent = kind === 'dish' ? 'Choose a photo of the dish first.' : 'Choose the photos of the recipe first.'
        return
      }
      const files = photos ? chosen.map(({ file }) => file) : []
      const said = photos ? hint.value : kind === 'text' ? text.value : link.value
      const mine = (asking = new AbortController())
      showKind()
      tellUnsent()
      const model = recipes.modelName(recipes.settings().model)
      message.textContent = kind === 'link' ? `${model} is fetching the page and reading it. This can take a minute or two…` : `${model} is reading. This can take a minute…`
      try {
        const scanned = await recipes.scan({ source: kind, text: said, pictures: files }, mine.signal)
        if (asking !== mine) return
        asking = null
        // The page the recipe is from is where it is from, where it does not say so itself.
        if (kind === 'link' && !scanned.typed.source) scanned.typed.source = said.trim()
        // The photos themselves are not let go of: they are the recipe's
        // once it is saved (`files`). Their previews are, with the dialog.
        close()
        edit(null, { ...scanned, pictures: files, kind })
      } catch (error) {
        if (asking !== mine) return
        asking = null
        showKind()
        tellUnsent()
        message.textContent = error?.message || String(error)
      }
    }
    reading = { dialog, close, busy: () => !!asking, refresh: () => { if (!asking) refreshReader() } }
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Add a recipe'), h('span.spacer'), h('button', { type: 'button', onclick: cancel }, 'Close')),
      // What is typed is checked by the core, which says what is wrong with it in words.
      h('form.body.fields', { onsubmit, novalidate: true },
        notReady,
        kinds,
        about,
        pictures,
        text,
        link,
        destination,
        message,
        h('div.actions', {}, h('button.link', { type: 'button', onclick: () => { if (asking) return; close(); edit(null) } }, 'Type it in instead'), h('span.spacer'), stopButton, h('button', { type: 'button', onclick: cancel }, 'Cancel'), readButton),
      ),
    )
    shell.append(dialog)
    dialog.addEventListener('cancel', (event) => { event.preventDefault(); cancel() })
    dialog.showModal()
    showKind()
    recipes.refreshModels()
  }

  /**
   * The form a recipe is written in: that of the recipe `id`, or of a new
   * one. `read` is what the model returned: `{ typed,
   * unclear, model, pictures, kind }`, which fills the form of a new one
   * in, to be checked before it is saved.
   */
  function edit(id, read = null) {
    const recipe = id ? recipes.recipe(id) : null
    if (id && !recipe) return
    editing?.close()
    const from = recipe || { title: '', source: '', servings: null, prepMinutes: null, cookMinutes: null, ingredients: [], steps: [], notes: '', tags: [], nutrition: null, ...read?.typed }
    const dialog = h('dialog.settings.task.recipeform')
    const title = h('input', { type: 'text', name: 'title', value: from.title, maxlength: '200', autocomplete: 'off' })
    const source = h('input', { type: 'text', name: 'source', value: from.source, maxlength: '500', autocomplete: 'off', placeholder: 'A book, a person, the address of a page' })
    const count = (name, value, max) => h('input', { type: 'number', name, value: value || '', min: '0', max: String(max), inputmode: 'numeric' })
    const servings = count('servings', from.servings, 999)
    const prep = count('prep', from.prepMinutes, 99999)
    const cook = count('cook', from.cookMinutes, 99999)

    // What goes into it: a line each, and headings over groups of them.
    let lines = from.ingredients.map((line) => ({ id: '', heading: false, amount: '', unit: '', name: '', note: '', ...line }))
    const lineRows = h('ul.lines')
    const field = (line, name, label, at, props = {}) =>
      h('input', { type: 'text', value: line[name], placeholder: label, 'aria-label': `${label}, line ${at + 1}`, autocomplete: 'off', oninput: (event) => { line[name] = event.target.value }, ...props })
    const move = (at, by) => {
      const next = [...lines]
      const [line] = next.splice(at, 1)
      next.splice(at + by, 0, line)
      lines = next
      showLines()
      tellUnsent()
    }
    function showLines(focus = -1) {
      lineRows.replaceChildren(...lines.map((line, at) =>
        h(line.heading ? 'li.subhead' : 'li', {},
          line.heading
            ? field(line, 'name', 'Heading', at, { class: 'name', maxlength: '200' })
            : [
              field(line, 'amount', 'Amount', at, { class: 'amount', maxlength: '40' }),
              field(line, 'unit', 'Unit', at, { class: 'unit', maxlength: '40', autocapitalize: 'none' }),
              field(line, 'name', 'Ingredient', at, { class: 'name', maxlength: '200' }),
              field(line, 'note', 'Note', at, { class: 'note', maxlength: '200' }),
            ],
          h('span.buttons', {},
            h('button', { type: 'button', disabled: at === 0, 'aria-label': `Move line ${at + 1} up`, title: 'Move up', onclick: () => move(at, -1) }, '↑'),
            h('button', { type: 'button', disabled: at === lines.length - 1, 'aria-label': `Move line ${at + 1} down`, title: 'Move down', onclick: () => move(at, 1) }, '↓'),
            h('button', { type: 'button', 'aria-label': `Remove line ${at + 1}`, title: 'Remove', onclick: () => { lines = lines.filter((each) => each !== line); showLines(); tellUnsent() } }, '×')))))
      if (focus >= 0) lineRows.children[focus]?.querySelector('input')?.focus()
    }
    const addLine = (heading) => {
      lines = [...lines, { id: '', heading, amount: '', unit: '', name: '', note: '' }]
      showLines(lines.length - 1)
      tellUnsent()
    }
    showLines()

    const steps = h('textarea', { name: 'steps', rows: '10' }, from.steps.join('\n\n'))
    const tags = h('input', { type: 'text', name: 'tags', value: from.tags.join(' '), autocomplete: 'off', autocapitalize: 'none' })
    const kcal = count('kcal', from.nutrition?.kcal, 99999)
    const protein = count('protein', from.nutrition?.protein, 9999)
    const carbs = count('carbs', from.nutrition?.carbs, 9999)
    const fat = count('fat', from.nutrition?.fat, 9999)
    const notes = h('textarea', { name: 'notes', rows: '4' }, from.notes)
    // The photos a recipe was read from are its photos, unless that is not wanted.
    const keep = h('input', { type: 'checkbox', name: 'keep', checked: true })

    const message = h('p.message', { role: 'status' })
    const whole = (input) => Math.max(0, Math.floor(Number(input.value) || 0))
    const typed = () => {
      const holds = { kcal: whole(kcal), protein: whole(protein), carbs: whole(carbs), fat: whole(fat) }
      const was = from.nutrition
      // Numbers that were worked out stay marked as that until they are changed.
      const estimated = !!was?.estimated && ['kcal', 'protein', 'carbs', 'fat'].every((name) => holds[name] === (was[name] || 0))
      return {
        title: title.value,
        source: source.value,
        servings: whole(servings) || null,
        prepMinutes: whole(prep) || null,
        cookMinutes: whole(cook) || null,
        ingredients: lines
          .filter((line) => (line.heading ? line.name.trim() : [line.amount, line.unit, line.name, line.note].some((part) => part.trim())))
          .map(({ id, heading, amount, unit, name, note }) => (heading ? { id, heading, amount: '', unit: '', name, note: '' } : { id, heading, amount, unit, name, note })),
        steps: splitSteps(steps.value),
        notes: notes.value,
        tags: splitTags(tags.value),
        nutrition: Object.values(holds).some(Boolean) ? { ...holds, estimated } : null,
      }
    }
    /** What the form held when it opened. */
    const opened = typed()
    const before = JSON.stringify(opened)
    const changed = () => JSON.stringify(typed()) !== before || (!recipe && !!read)
    /** What was last said to have been changed on another device too. */
    let warned = ''
    const close = () => {
      if (editing?.dialog === dialog) editing = null
      dialog.remove()
      tellUnsent()
    }
    const cancel = () => {
      if (changed() && !confirm(read ? 'Discard the recipe that was read?' : 'Discard what you typed?')) return
      close()
    }
    /**
     * Writes the recipe. Gives its id, or nothing when it is not written:
     * the core refuses it, or something changed here was changed on
     * another device too while the form was open. That is said once, and
     * written over only when the cook saves again. With `unasked`, when
     * the form is left without the cook's say, nobody can be asked: what
     * the other device made of those fields stays, and the rest of what
     * was typed is written.
     */
    const save = (unasked = false) => {
      const now = typed()
      message.textContent = ''
      if (recipe) {
        // What the form left as it found it stays as it is now, not as it was then.
        now.untouched = RECIPE_FIELDS.map(([name]) => name).filter((name) => same(now[name], opened[name]))
        const current = recipes.recipe(id)
        const both = RECIPE_FIELDS.filter(([name]) =>
          current && !now.untouched.includes(name) && !same(current[name], recipe[name]) && !same(current[name], now[name]))
        const names = both.map(([, name]) => name).join(', ')
        if (unasked) {
          // Also after the warning: it was read, perhaps, but it was not answered.
          now.untouched.push(...both.map(([name]) => name))
        } else if (both.length && warned !== names) {
          warned = names
          message.textContent = changedElsewhere(both.map(([, name]) => name))
          return null
        }
      } else if (read) now.origin = read.kind
      let saved = null
      if (!attempt(() => { saved = recipes.saveRecipe(id, now) }, message)) return null
      return saved
    }
    /** Keeps what the recipe was read from with it: the pages, or the dish. */
    const keepPictures = (saved) => {
      if (read?.pictures?.length && keep.checked) addPhotos(saved, read.pictures, read.kind === 'paper' ? 'page' : 'dish')
    }
    const onsubmit = (event) => {
      event.preventDefault()
      if (recipe && !changed()) return close()
      const saved = save()
      if (!saved) return
      close()
      if (!recipe) {
        say(`“${recipes.recipe(saved)?.title}” is added.`)
        openRecipe(saved)
        keepPictures(saved)
      }
    }
    editing = {
      dialog,
      changed,
      // Leaves the form without the user's say (the page closes, the site
      // is signed out): what was typed is kept if the core will take it,
      // but not over what another device changed meanwhile. What the model
      // read is not: that is a recipe only once the cook has checked it
      // and said so. Until then it is a draft, which the browser warns of
      // losing (`hasDraft`) and which goes with the form.
      close: () => {
        if (!read && changed()) save(true)
        close()
      },
    }
    const reader = read && recipes.modelName(read.model)
    const original = read?.kind === 'link' && linkOf(read.typed.source)
    dialog.append(
      h('header.bar', {}, h('strong', {}, recipe ? 'Recipe' : read ? 'Check the recipe' : 'New recipe'), h('span.spacer'), h('button', { type: 'button', onclick: cancel }, 'Close')),
      h('form.body.fields', { onsubmit, oninput: tellUnsent },
        read && h('div.read', {},
          h('p', {}, read.kind === 'dish'
            ? `${reader} suggests this from the photo: a guess at how the dish is made, not the recipe it was cooked from. Correct what you know better.`
            : `${reader} read this. Check it against the original before you save: amounts above all.`),
          original && h('a', { href: original.href, target: '_blank', rel: 'noopener noreferrer' }, `Original recipe on ${original.host}`),
          read.unclear.length > 0 && h('p', {}, 'Not certain:'),
          read.unclear.length > 0 && h('ul.unclear', {}, read.unclear.map((what) => h('li', {}, what)))),
        h('label', {}, 'Title', title),
        h('label', {}, 'From', source),
        h('div.cols', {}, h('label', {}, 'Servings', servings), h('label', {}, 'Prepare (min)', prep), h('label', {}, 'Cook (min)', cook)),
        h('div.linesfield', { role: 'group', 'aria-label': 'Ingredients' },
          h('span', {}, 'Ingredients'),
          lineRows,
          h('div.row', {}, h('button', { type: 'button', onclick: () => addLine(false) }, 'Add an ingredient'), h('button', { type: 'button', onclick: () => addLine(true) }, 'Add a heading'))),
        h('label', {}, 'Steps', steps, h('span.hint', {}, 'One step a line; an empty line between them reads better.')),
        h('label', {}, 'Tags', tags, h('span.hint', {}, 'Several: with a space between them.')),
        h('div.cols.four', { role: 'group', 'aria-label': 'What a serving holds' },
          h('label', {}, 'kcal', kcal), h('label', {}, 'Protein (g)', protein), h('label', {}, 'Carbs (g)', carbs), h('label', {}, 'Fat (g)', fat)),
        h('span.hint', {}, from.nutrition?.estimated ? 'What a serving holds: estimated from the ingredients, not measured.' : 'What a serving holds, if you know it.'),
        h('label', {}, 'Notes', notes),
        read?.pictures?.length > 0 && h('label.option', {}, keep, h('span', {}, h('strong', {}, read.pictures.length === 1 ? 'Keep the photo with the recipe' : `Keep the ${read.pictures.length} photos with the recipe`), h('span.hint', {}, 'As they were taken, encrypted like the recipe.'))),
        message,
        h('div.actions', {}, h('span.spacer'), h('button', { type: 'button', onclick: cancel }, 'Cancel'), h('button.primary', { type: 'submit' }, recipe ? 'Save' : 'Add the recipe')),
      ),
    )
    shell.append(dialog)
    // Escape asks before it throws away what was typed.
    dialog.addEventListener('cancel', (event) => { event.preventDefault(); cancel() })
    dialog.showModal()
    tellUnsent()
    if (!read) title.focus()
  }

  function showSettings() {
    const dialog = h('dialog.settings')
    const close = () => {
      if (settingsShown?.dialog === dialog) settingsShown = null
      dialog.remove()
    }
    const keyTitle = h('strong')
    const keyHint = h('span.hint')
    const keyState = h('span.hint')
    const key = h('input', { type: 'password', name: 'apikey', placeholder: 'sk-ant-…', 'aria-label': 'API key', autocomplete: 'off', spellcheck: 'false' })
    const keyMessage = h('p.message', { role: 'status' })
    const forgetKey = h('button.danger', { type: 'button', onclick: () => {
      if (!confirm(`Forget the ${provider.value === 'openai' ? 'OpenAI' : 'Claude'} API key on all your devices?`)) return
      keyMessage.textContent = ''
      attempt(() => recipes.setKey(''), keyMessage)
    } }, 'Forget the key')
    const saveKey = (event) => {
      event.preventDefault()
      keyMessage.textContent = ''
      if (!key.value.trim()) return
      if (!attempt(() => recipes.setKey(key.value), keyMessage)) return
      // What is kept now is said above: how the key ends.
      key.value = ''
    }
    const language = h('input', { type: 'text', name: 'language', maxlength: '60', autocomplete: 'off', 'aria-label': 'Language', onchange: () => { attempt(() => recipes.setLanguage(language.value)); refresh() } })
    const provider = h('select', { name: 'provider', 'aria-label': 'Provider', onchange: () => {
      attempt(() => recipes.setModel(recipes.defaultModel(provider.value)))
      refresh()
    } }, h('option', { value: 'anthropic' }, 'Claude'), h('option', { value: 'openai' }, 'ChatGPT (OpenAI)'))
    const model = h('select', { name: 'model', 'aria-label': 'Model', onchange: () => attempt(() => recipes.setModel(model.value)) })
    const modelHint = h('span.hint')
    const modelGone = h('p.message', { role: 'status' })
    let displayedProvider
    /** The choices of a model as they were last shown: made again only when they change, not under an open list. */
    let displayedModels
    // The settings are the account's: another device may change them while this is open.
    const refresh = () => {
      const settings = recipes.settings()
      const current = providerOf(settings.model)
      provider.value = current
      if (current !== displayedProvider) {
        displayedProvider = current
        key.value = ''
        keyMessage.textContent = ''
        const openai = current === 'openai'
        keyTitle.textContent = openai ? 'OpenAI API key' : 'API key for Claude'
        key.placeholder = openai ? 'sk-…' : 'sk-ant-…'
        keyHint.textContent = openai
          ? 'Use a key from platform.openai.com. OpenAI bills API usage separately from your ChatGPT subscription.'
          : 'Use a key from the Claude Console (platform.claude.com). Anthropic bills API usage separately from your Claude subscription.'
        modelHint.textContent = openai
          ? 'Smaller models such as mini cost less. Larger ones suit more complex recipes.'
          : 'Opus works best for handwriting and identifying dishes. Sonnet costs less, and Haiku suits printed recipes and text.'
      }
      const offered = recipes.models().filter(({ id }) => providerOf(id) === current).map(({ id, name }) => ({ id, name, gone: false }))
      // The model that was chosen is shown for as long as it is: also one that is gone, or that this device has not heard of.
      const choices = offered.some(({ id }) => id === settings.model)
        ? offered
        : [{ id: settings.model, name: recipes.modelName(settings.model), gone: !settings.modelAvailable }, ...offered]
      if (JSON.stringify(choices) !== displayedModels) {
        displayedModels = JSON.stringify(choices)
        model.replaceChildren(...choices.map(({ id, name, gone }) => h('option', { value: id, disabled: gone }, gone ? `${name} (no longer available)` : name)))
      }
      modelGone.textContent = settings.modelAvailable ? '' : offered.length
        ? `${recipes.modelName(settings.model)} is no longer available. Choose another model to read recipes with.`
        : 'This key has no model that can read recipes. Use another key or another provider.'
      keyState.textContent = settings.hasKey ? `A key is kept${settings.keyEnding ? `: it ends in ${settings.keyEnding}` : ''}.` : 'No key yet.'
      forgetKey.classList.toggle('hidden', !settings.hasKey)
      if (document.activeElement !== language) language.value = settings.language
      model.value = settings.model
    }
    refresh()
    settingsShown = { dialog, refresh }
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Settings'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {},
        h('label.setting', {}, h('strong', {}, 'Provider'), provider),
        h('label.setting', {}, h('span', {}, h('strong', {}, 'Model'), modelHint), model),
        modelGone,
        h('div.option', {}, h('span', {}, keyTitle, keyHint,
          h('span.hint', {}, 'Each provider’s key is encrypted and synced across your devices. It is sent to that provider alone: to read a recipe, and to see which models there are.'),
          keyState)),
        h('form.fields.key', { onsubmit: saveKey }, h('div.row', {}, key, h('button', { type: 'submit' }, 'Keep this key')), keyMessage),
        forgetKey,
        h('hr'),
        h('label.setting', {}, h('span', {}, h('strong', {}, 'Language'), h('span.hint', {}, 'Every recipe that is read is written down in this language, whatever it was written in. Recipes that are there stay as they are.')), language),
        h('hr'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Export all recipes'), h('span.hint', {}, 'A readable .json file with every recipe and saved view. Photos and API keys are left out. Keep a copy outside this browser and your server.'))),
        h('button', { type: 'button', onclick: () => { close(); exportRecipes() } }, 'Export…'),
        h('hr'),
        accountSetting(),
        h('hr'),
        h('p.hint', {}, 'Signed in as ', h('strong', {}, session.username), ' on ', new URL(session.server).host),
      ),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    recipes.refreshModels()
  }

  function exportRecipes() {
    const json = recipes.exportJson()
    const n = JSON.parse(json).recipes.length
    const link = h('a', { href: URL.createObjectURL(new Blob([json], { type: 'application/json' })), download: `myrecipes-${new Date().toISOString().slice(0, 10)}.json` })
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

  /** Stops the work on the recipes and waits until all of it is stored. */
  async function shut() {
    reading?.close()
    editing?.close()
    viewer?.close()
    recipes.stop()
    releaseTab()
    await recipes.writes
    records.close()
  }

  recipes.addEventListener('change', () => { render(); tellUnsent() })
  recipes.addEventListener('status', () => tellUnsent())
  recipes.addEventListener('fetching', () => render())
  recipes.addEventListener('synced', ({ detail: outcome }) => {
    render()
    if (outcome.recipe_notice) say(outcome.recipe_notice)
    // The server has the deletions now: it can let go of the photos that went with them.
    if (!outcome.more) recipes.tidyAfterSync()
  })
  // The account may be full of what an upload that stopped left there: see `reclaimAfterRefusal`.
  recipes.addEventListener('refused', () => recipes.reclaimAfterRefusal())
  recipes.addEventListener('signedout', async () => {
    // The session ended on the server, as it does when the password is
    // changed. The recipes stay in this browser, unsent changes included,
    // and sync again after signing in.
    await shut()
    leaveSignedOut('myrecipes', session)
  })
  window.addEventListener('pagehide', () => editing?.close())

  claimTab(session, async () => {
    await shut()
    showTakenOver('myrecipes')
  }, 'myrecipes')

  show(shell)
  render()
  recipes.start()
  // For tests and for debugging in the console.
  window.myrecipes = { recipes }
}

startApp({ app: 'myrecipes', open: openRecipes, signIn: showSignIn })
