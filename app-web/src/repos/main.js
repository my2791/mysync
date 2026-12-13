import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { h, saveJson } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { saveSession, setUnsent } from '../storage.js'
import { claimTab, releaseTab } from '../tab.js'
import { updateNotice } from '../update.js'
import { Repos } from './repos.js'

// What was read from the providers is asked again when the app comes back
// to the front after this long.
const STALE = 10 * 60 * 1000

const PROVIDERS = { github: 'GitHub', gitlab: 'GitLab' }
const FILTERS = [
  ['all', 'All repositories', () => true],
  ['behind', 'Out of date', (row) => row.behind],
  ['missing', 'Missing a copy', (row) => row.missing.length > 0],
  ['same', 'Up to date', (row) => row.state === 'same'],
  ['failing', 'Checks failing', (row) => row.copies.some((copy) => copy.ci === 'failed')],
  ['requests', 'With open requests', (row) => row.copies.some((copy) => copy.requests > 0)],
]

const howMany = (n, one, many = `${one}s`) => `${n} ${n === 1 ? one : many}`

/** How long ago, in a few words: "just now", "3 hours ago", "on 3 Dec 2025". */
function ago(at, now = Date.now()) {
  const minutes = Math.round((now - at) / 60000)
  if (minutes < 1) return 'just now'
  if (minutes < 60) return `${howMany(minutes, 'minute')} ago`
  const hours = Math.round(minutes / 60)
  if (hours < 24) return `${howMany(hours, 'hour')} ago`
  const days = Math.round(hours / 24)
  if (days < 31) return `${howMany(days, 'day')} ago`
  const then = new Date(at)
  return `on ${then.toLocaleDateString([], { day: 'numeric', month: 'short', year: 'numeric' })}`
}
const when = (at) => h('time', { datetime: new Date(at).toISOString(), title: new Date(at).toLocaleString() }, ago(at))

/** Where an account is, without the `https://`. */
const place = (account) => account.host.replace(/^https:\/\//, '')

function showSignIn(last, notice = '') {
  show(signInForm({
    here: 'repos',
    title: 'myrepos',
    intro: 'Your git repositories on GitHub and GitLab, side by side. Sign in with the same server, username and password as for your notes.',
    last,
    notice,
    async enter(server, username, password, code) {
      const session = await signIn(server, username, password, code)
      saveSession(session)
      await openRepos(session)
    },
  }))
}

async function openRepos(session) {
  const { records, model: repos } = await openStored(Repos, session, 'myrepos', 'accounts')

  let filter = 'all'
  /**
   * What each account's provider said, by the account's id: `{ state:
   * 'loading' | 'ok' | 'error', repos, partial, login, cut, error, at, run }`.
   * An account that fails keeps the repositories it showed before; `partial`
   * says that `repos` are only those read so far, the first time it is read.
   * It starts with what was read the last time the app was open.
   */
  const loads = new Map(repos.cache().map(({ account, ...read }) => [account, { ...read, state: 'ok', error: '', partial: false, run: 0 }]))
  let run = 0
  /** Keeps what is read in full for the next time the app is opened. */
  const keep = () => repos.keep([...loads].filter(([, load]) => load.repos && !load.partial).map(([account, { login, at, cut, repos }]) => ({ account, login: login || '', at: at || 0, cut: !!cut, repos })))

  const status = statusButton(repos)
  const search = h('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search repositories', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', oninput: () => renderRows() })
  const filters = h('ul.notes.filters')
  const accountList = h('ul.notes.accounts')
  const heading = h('strong.heading-text')
  const updated = h('span.updated')
  const refreshButton = h('button', { type: 'button', onclick: () => refresh() }, 'Refresh')
  const banner = h('div.banner.hidden', { role: 'status' })
  const body = h('div.repos')
  const toast = h('div.toast.hidden', { role: 'status' })
  const pane = h('main.pane', {},
    h('header.bar', {},
      h('button.back', { type: 'button', 'aria-label': 'Filters and accounts', onclick: () => { shell.dataset.open = 'list' } }, '‹ Accounts'),
      heading,
      h('span.spacer'),
      updated,
      refreshButton,
    ),
    banner,
    body,
  )
  const shell = h('div.shell', { 'data-open': 'note' },
    h('aside.sidebar', {},
      updateNotice('myrepos', () => repos.writes),
      h('header.bar', {}, search),
      h('div.lists', {},
        filters,
        h('h2.section', {}, 'Accounts'),
        accountList,
        h('div.add', {}, h('button', { type: 'button', onclick: () => editAccount(null) }, 'Add account')),
      ),
      appMenu('repos'),
      h('footer.bar', {}, status, h('span.spacer'), h('button.link', { type: 'button', onclick: () => showSettings() }, 'Settings')),
    ),
    pane,
    toast,
  )

  /** The accounts that have been read at least once, as the core compares them. */
  const rows = () => {
    const loaded = repos.accounts().filter((account) => loads.get(account.id)?.repos).map((account) => ({ account: account.id, repos: loads.get(account.id).repos, partial: !!loads.get(account.id).partial }))
    return repos.overview(loaded)
  }

  /** Asks the providers again: every account, or only `ids`. */
  function refresh(ids = repos.accounts().map((account) => account.id)) {
    for (const id of ids) {
      const mine = ++run
      const before = loads.get(id)
      loads.set(id, { ...before, state: 'loading', run: mine })
      // Read for the first time, its repositories show as they come; one
      // that shows some already keeps them until all the new ones are here.
      const first = !before?.repos || before.partial
      const some = (soFar) => {
        if (!first || loads.get(id)?.run !== mine) return
        loads.set(id, { ...loads.get(id), repos: soFar, partial: true })
        render()
      }
      repos.load(id, some).then(
        (read) => ({ ...read, state: 'ok', error: '', partial: false, at: Date.now() }),
        (error) => ({ ...loads.get(id), state: 'error', error: error?.message || String(error) }),
      ).then((result) => {
        // Asked again meanwhile, or the account is gone: this answer is old.
        if (loads.get(id)?.run !== mine) return
        loads.set(id, { ...result, run: mine })
        if (result.state === 'ok') keep()
        render()
      })
    }
    render()
  }

  /** Follows what a sync or an edit did to the accounts: new ones are read, gone ones forgotten. */
  function follow(changed = []) {
    const accounts = repos.accounts()
    const gone = [...loads.keys()].filter((id) => !accounts.some((account) => account.id === id))
    for (const id of gone) loads.delete(id)
    if (gone.length) keep()
    const fresh = accounts.filter((account) => !loads.has(account.id) || changed.includes(account.id)).map((account) => account.id)
    if (fresh.length) refresh(fresh)
    else render()
  }

  function renderSidebar(all) {
    filters.replaceChildren(...FILTERS.map(([id, name, test]) => {
      const n = all.filter(test).length
      return h('li', { class: id === filter ? 'selected' : '' },
        h('button', { type: 'button', onclick: () => { filter = id; shell.dataset.open = 'note'; render() } },
          h('span.title', {}, name, h('span.count', {}, String(n)))))
    }))
    const accounts = repos.accounts()
    accountList.replaceChildren(...accounts.map((account) => {
      const load = loads.get(account.id)
      const said = load?.state === 'error' ? h('span.meta.problem', {}, load.error)
        : load?.state === 'loading' && (!load.repos || load.partial) ? h('span.meta', {}, load.repos ? `Reading… ${load.repos.length} so far` : 'Reading…')
        : load?.repos ? h('span.meta', {}, `${howMany(load.repos.length, 'repository', 'repositories')}${load.cut ? ' and more' : ''}${load.login ? ` · ${load.login}` : ''}`)
        : h('span.meta', {}, ' ')
      return h('li', {},
        h('button', { type: 'button', 'aria-label': `Edit the account ${account.name}`, onclick: () => editAccount(account.id) },
          h('span.title', {}, account.conflictOf && h('span.badge', {}, 'Conflict copy'), account.name),
          h('span.meta', {}, account.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), `${PROVIDERS[account.provider]} · ${place(account)}`),
          said,
        ))
    }))
    if (!accounts.length) accountList.replaceChildren(h('li.none', {}, repos.fetching ? 'Fetching your accounts…' : 'No accounts yet.'))
  }

  /** One copy of a repository: where it is, its latest commit, and what is going on there. */
  function copyLine(copy, account) {
    const state = { newest: 'Newest', behind: 'Behind', empty: 'Empty', differs: 'Differs' }[copy.state]
    const checks = { passed: 'Checks passed', failed: 'Checks failed', running: 'Checks running' }[copy.ci]
    const requests = account?.provider === 'gitlab' ? howMany(copy.requests, 'merge request') : howMany(copy.requests, 'pull request')
    return h('div.copy', { 'data-state': copy.state || 'none' },
      h('span.where', {}, account?.name || 'Account'),
      h('div.what', {},
        h('span.path', {},
          /^https?:\/\//.test(copy.url) ? h('a', { href: copy.url, target: '_blank', rel: 'noopener noreferrer' }, copy.path) : copy.path,
          copy.private && h('span.tag', {}, 'private'),
          copy.archived && h('span.tag', {}, 'archived'),
          copy.fork && h('span.tag', {}, 'fork'),
        ),
        copy.commit
          ? h('span.commit', {}, h('code', { title: copy.commit }, copy.commit.slice(0, 7)), ' ', copy.title)
          : h('span.commit.none', {}, 'Nothing in it yet.'),
        h('span.facts', {},
          copy.branch && h('span', {}, copy.branch),
          copy.committedAt != null && h('span', {}, 'committed ', when(copy.committedAt)),
          copy.activeAt != null && h('span', {}, account?.provider === 'gitlab' ? 'active ' : 'pushed ', when(copy.activeAt)),
          copy.requests > 0 && h('span.requests', {}, `${requests} open`),
        ),
      ),
      h('div.marks', {},
        state && h('span.mark', { 'data-kind': copy.state }, state),
        checks && h('span.mark', { 'data-kind': copy.ci }, checks),
      ),
    )
  }

  function renderRows(all = rows()) {
    const accounts = repos.accounts()
    const byId = new Map(accounts.map((account) => [account.id, account]))
    const [, name, test] = FILTERS.find(([id]) => id === filter)
    heading.textContent = name
    const reading = accounts.some((account) => loads.get(account.id)?.state === 'loading')
    refreshButton.disabled = reading || !accounts.length
    refreshButton.textContent = reading ? 'Reading…' : 'Refresh'
    const times = accounts.map((account) => !loads.get(account.id)?.partial && loads.get(account.id)?.at).filter(Boolean)
    updated.replaceChildren(...(times.length ? ['Read ', when(Math.min(...times))] : []))

    const failed = accounts.filter((account) => loads.get(account.id)?.state === 'error')
    const cut = accounts.filter((account) => loads.get(account.id)?.cut)
    banner.classList.toggle('hidden', !failed.length && !cut.length)
    banner.replaceChildren(
      ...failed.map((account) => h('p', {}, h('strong', {}, `${account.name} could not be read. `), loads.get(account.id).error, ' ',
        h('button.link', { type: 'button', onclick: () => editAccount(account.id) }, 'Edit the account'))),
      ...cut.map((account) => h('p', {}, `${account.name} has more repositories than are read at once; only the first ${loads.get(account.id).repos.length} are shown.`)),
    )

    if (!accounts.length) {
      return body.replaceChildren(h('div.welcome', {},
        h('h2', {}, repos.fetching ? 'Fetching your accounts…' : 'No accounts yet'),
        h('p', {}, 'Add your accounts with GitHub and GitLab, as many as you have. Their repositories are listed here by name, each with its copies side by side: whether a copy is up to date with the others, behind, or missing.'),
        h('p.hint', {}, 'Each account needs a token; one that may only read is enough to look. It is encrypted with your password like everything else in mysync, and used only from your own devices, straight to GitHub or GitLab.'),
        h('button.primary', { type: 'button', onclick: () => editAccount(null) }, 'Add account'),
      ))
    }
    const words = search.value.toLowerCase().split(/\s+/).filter(Boolean)
    const found = all.filter(test).filter((row) => words.every((word) => row.name.toLowerCase().includes(word) || row.copies.some((copy) => copy.path.toLowerCase().includes(word))))
    if (!found.length) {
      const nothing = !all.length && reading ? 'Reading your repositories…'
        : !all.length ? 'No repositories were found in your accounts.'
        : words.length ? 'No repository matches.'
        : 'No repository is like that.'
      return body.replaceChildren(h('p.nothing', {}, nothing))
    }
    body.replaceChildren(...found.map((row) =>
      h('article.repo', { 'data-state': row.state },
        h('header', {}, h('h3', {}, row.name), row.text && h('span.state', { 'data-state': row.state }, row.text),
          row.behind && row.copies.length > 1 && h('button.link.update', { type: 'button', onclick: () => bringUpToDate(row) }, 'Bring up to date…')),
        ...row.copies.map((copy) => copyLine(copy, byId.get(copy.account))),
        ...row.missing.map((id) => h('div.copy.absent', { 'data-state': 'missing' },
          h('span.where', {}, byId.get(id)?.name || 'Account'),
          h('div.what', {}, h('span.commit.none', {}, 'No copy here.')),
          h('div.marks', {}, h('span.mark', { 'data-kind': 'missing' }, 'Missing')),
        )),
      )))
  }

  function render() {
    const all = rows()
    renderSidebar(all)
    renderRows(all)
  }

  /** The form an account is written in; `id` is null for a new one. */
  function editAccount(id) {
    const account = repos.accounts().find((account) => account.id === id)
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const provider = h('select', { name: 'provider', 'aria-label': 'Provider' }, Object.entries(PROVIDERS).map(([value, name]) => h('option', { value, selected: (account?.provider || 'github') === value }, name)))
    const plain = { type: 'text', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', 'data-1p-ignore': true, 'data-lpignore': 'true' }
    const name = h('input', { ...plain, name: 'name', autocapitalize: 'words', value: account?.name ?? '' })
    // The provider's own site is the rule, and is not written out.
    const own = (provider) => `https://${provider}.com`
    const host = h('input', { ...plain, name: 'host', inputmode: 'url', value: account && account.host !== own(account.provider) ? place(account) : '' })
    const token = h('input', { ...plain, type: 'password', name: 'token', autocomplete: 'new-password', placeholder: account ? 'Unchanged' : '' })
    const hint = h('p.hint')
    const message = h('p.message', { role: 'status' })
    const describe = () => {
      const gitlab = provider.value === 'gitlab'
      name.placeholder = PROVIDERS[provider.value]
      host.placeholder = gitlab ? 'gitlab.com' : 'github.com'
      const site = /^[\w.:-]+$/.test(host.value.trim()) ? `https://${host.value.trim()}` : own(provider.value)
      const page = gitlab ? `${site}/-/user_settings/personal_access_tokens` : `${site}/settings/personal-access-tokens`
      hint.replaceChildren(
        gitlab
          ? 'A personal access token with the read_api scope. To bring copies up to date from the iPhone app, add read_repository, and write_repository where copies are to be written. '
          : 'A fine-grained token with read-only access to Contents, Metadata, Pull requests and Commit statuses of all repositories; or a classic token with the repo scope. To bring its copies up to date from the iPhone app, Contents needs to be read and write. ',
        h('a', { href: page, target: '_blank', rel: 'noopener noreferrer' }, `Make one at ${PROVIDERS[provider.value]}`),
        '. The app only reads with it, unless you ask it to bring a copy up to date.',
      )
    }
    provider.onchange = describe
    host.oninput = describe
    describe()
    const onsubmit = (event) => {
      event.preventDefault()
      let saved
      try {
        saved = repos.saveAccount(id, { provider: provider.value, host: host.value, name: name.value, token: token.value })
      } catch (error) {
        message.textContent = error?.message || String(error)
        return
      }
      close()
      follow([saved])
    }
    const remove = () => {
      if (!confirm(`Remove the account “${account.name}”?\n\nIts token is removed from all your devices. Nothing changes at ${PROVIDERS[account.provider]}.`)) return
      repos.deleteAccount(id)
      close()
      follow()
      say(`“${account.name}” is removed.`)
    }
    dialog.append(
      h('header.bar', {}, h('strong', {}, account ? 'Edit account' : 'Add account'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('form.body.fields', { onsubmit, autocomplete: 'off' },
        h('label', {}, 'Provider', provider),
        h('label', {}, 'Name', name),
        h('label', {}, 'Address, for a server of your own', host),
        h('label', {}, 'Token', token),
        hint,
        message,
        h('div.actions', {},
          account && h('button.danger', { type: 'button', onclick: remove }, 'Remove'),
          h('span.spacer'),
          h('button.primary', { type: 'submit' }, 'Save'),
        ),
      ),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    ;(account ? token : name).focus()
  }

  /**
   * How to bring one copy of a repository up to date with another: which
   * one with which is chosen here, and the rest is a line for a terminal.
   */
  function bringUpToDate(row) {
    const byId = new Map(repos.accounts().map((account) => [account.id, account]))
    const who = (copy) => byId.get(copy.account)?.name || 'Account'
    const dialog = h('dialog.settings.bring')
    const close = () => dialog.remove()
    // The newest copy is the one the others follow, unless told otherwise.
    let from = Math.max(0, row.copies.findIndex((copy) => copy.state === 'newest'))
    let to = row.copies.findIndex((copy, index) => index !== from && ['behind', 'empty'].includes(copy.state))
    if (to < 0) to = from === 0 ? 1 : 0
    const choice = (label, chosen) => h('select', { 'aria-label': label }, row.copies.map((copy, index) => h('option', { value: index, selected: index === chosen }, `${who(copy)} · ${copy.path}`)))
    const fromSelect = choice('From', from)
    const toSelect = choice('To', to)
    const what = h('p.what')
    const command = h('pre.command', { tabindex: '0' })
    const copyButton = h('button.primary', { type: 'button' }, 'Copy command')
    const hint = h('p.hint')
    const describe = () => {
      const [source, target] = [row.copies[from], row.copies[to]]
      let line = ''
      let problem = ''
      try {
        line = repos.updateCommand({ account: source.account, path: source.path }, { account: target.account, path: target.path }, source.branch)
      } catch (error) {
        problem = error?.message || String(error)
      }
      what.textContent = problem || `Brings the branch ${source.branch} and the tags of ${target.path} at ${who(target)} up to date with ${who(source)}.`
      command.textContent = line
      command.classList.toggle('hidden', !line)
      copyButton.disabled = !line
      hint.textContent = line
        ? `Paste it into a terminal on a computer where git is signed in to both. Nothing is overwritten: git refuses when ${who(target)} has commits that ${who(source)} does not have. A browser may not talk to GitHub or GitLab in git's own way, so this page cannot do it itself; the iPhone app can.`
        : ''
    }
    // Choosing the same copy on both sides swaps them.
    fromSelect.onchange = () => {
      const chosen = Number(fromSelect.value)
      if (chosen === to) { to = from; toSelect.value = String(to) }
      from = chosen
      describe()
    }
    toSelect.onchange = () => {
      const chosen = Number(toSelect.value)
      if (chosen === from) { from = to; fromSelect.value = String(from) }
      to = chosen
      describe()
    }
    copyButton.onclick = async () => {
      try {
        await navigator.clipboard.writeText(command.textContent)
        say('The command is copied. Paste it into a terminal.')
        close()
      } catch {
        // No clipboard here: the line is selected, to copy by hand.
        getSelection().selectAllChildren(command)
      }
    }
    describe()
    dialog.append(
      h('header.bar', {}, h('strong', {}, `Bring ${row.name} up to date`), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body.fields', {},
        h('label', {}, 'From', fromSelect),
        h('label', {}, 'To', toSelect),
        what,
        command,
        hint,
        h('div.actions', {}, h('span.spacer'), copyButton),
      ),
    )
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
  }

  function showSettings() {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    dialog.append(
      h('header.bar', {}, h('strong', {}, 'Settings'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {},
        h('div.option', {}, h('span', {}, h('strong', {}, 'Accounts'), h('span.hint', {}, 'Your accounts with GitHub and GitLab are in the list on the left; choose one to change its name or its token, or to remove it. The repositories are read from your own device, straight from GitHub and GitLab; what they last said is kept in this browser, encrypted, so that the list is there at once the next time.'))),
        h('hr'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Provider accounts as JSON'), h('span.hint', {}, 'Includes provider names, hosts and access tokens. Git contents stay with the provider.'))),
        h('button', { type: 'button', onclick: () => {
          if (!confirm('Export accounts without encryption? Anyone with this file can read and use your repository access tokens.')) return
          saveJson('myrepos-accounts', repos.replica.export_repo_accounts_json())
          close()
          say('Exported provider accounts. Keep the unencrypted JSON file somewhere safe.')
        } }, 'Save accounts JSON…'),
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

  let toastTimer = null
  function say(text) {
    toast.textContent = text
    toast.classList.remove('hidden')
    clearTimeout(toastTimer)
    toastTimer = setTimeout(() => toast.classList.add('hidden'), 8000)
  }

  /** Stops the work on the accounts and waits until all of it is stored. */
  async function shut() {
    repos.stop()
    releaseTab()
    await repos.writes
    records.close()
  }

  const tellUnsent = () => setUnsent('myrepos', repos.unsent)
  repos.addEventListener('change', () => { render(); tellUnsent() })
  repos.addEventListener('status', () => tellUnsent())
  repos.addEventListener('fetching', () => render())
  repos.addEventListener('synced', ({ detail: outcome }) => {
    follow(outcome.changed)
    if (outcome.conflicts.some((conflict) => repos.accounts().some((account) => account.id === conflict.copy_id))) {
      say('An account was changed on two devices at once. Both versions were kept; remove the one that is not right.')
    }
  })
  repos.addEventListener('signedout', async () => {
    // The session ended on the server, as it does when the password is
    // changed. The accounts stay in this browser and sync again after
    // signing in.
    await shut()
    leaveSignedOut('myrepos', session)
  })
  // What the providers said a while ago is asked again: on opening, and
  // when the app is back at the front.
  const refreshOld = () => {
    const old = repos.accounts().filter((account) => {
      const load = loads.get(account.id)
      return load && load.state !== 'loading' && Date.now() - (load.at || 0) > STALE
    })
    if (old.length) refresh(old.map((account) => account.id))
  }
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible' && !repos.stopped) refreshOld()
  })

  claimTab(session, async () => {
    await shut()
    showTakenOver('myrepos')
  }, 'myrepos')

  show(shell)
  follow()
  refreshOld()
  repos.start()
  // For tests and for debugging in the console.
  window.myrepos = { repos, refresh }
}

startApp({ app: 'myrepos', open: openRepos, signIn: showSignIn })
