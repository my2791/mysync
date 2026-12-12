// The accounts with GitHub and GitLab on this device: the same replica and
// sync as the notes app (notes.js), with what the core knows about
// repositories on top. The repositories themselves are not synced: they are
// asked of the providers, straight from this browser, and what they last
// said is kept here, sealed, so that the app opens with it at once. The core writes each
// request and reads each answer, and a token never leaves it but in a
// request to the provider it is for.

import { core, send } from '../api.js'
import { loadRepoCache, saveRepoCache } from '../storage.js'
import { Synced } from '../sync.js'

// The repositories come 50 or 100 at a time; an account with more than this
// many pages has the rest left out, and the screen says so.
const PAGES = 40

export class Repos extends Synced {
  /** The accounts by name: `{ id, provider, host, name, unsent, conflictOf }`, never the token. */
  accounts() {
    return JSON.parse(this.replica.repo_accounts())
  }

  /**
   * Writes an account, a new one without `id`; `typed` is `{ provider, host,
   * name, token }`, the token empty to keep the one it has. Says which
   * account it is.
   */
  saveAccount(id, typed) {
    const saved = core(() => this.replica.save_repo_account(id || '', JSON.stringify(typed), Date.now()))
    this.changed()
    return saved
  }

  /** Removes an account, and its token with it. */
  deleteAccount(id) {
    core(() => this.replica.delete_repo_account(id, Date.now()))
    this.changed()
  }

  /**
   * Asks the account's provider for its repositories: `{ login, repos, cut }`,
   * `cut` when there are more than were read. Fails with the reason in words.
   * They come a page at a time: `some(repos)` is told those read so far
   * after each page but the last.
   */
  async load(id, some = () => {}) {
    const repos = []
    let login = ''
    let after = ''
    for (let page = 0; page < PAGES; page++) {
      const answer = await send(core(() => this.replica.repos_request(id, after)))
      const read = JSON.parse(core(() => this.replica.repos_page(id, answer)))
      repos.push(...read.repos)
      login = read.login || login
      if (!read.next) return { login, repos, cut: false }
      after = read.next
      some(repos.slice())
    }
    return { login, repos, cut: true }
  }

  /**
   * Every repository by name, with how its copies compare; `loaded` is
   * `[{ account, repos, partial }]`, the accounts that could be read,
   * `partial` for one that is still being read.
   */
  overview(loaded) {
    return JSON.parse(this.replica.repo_overview(JSON.stringify(loaded)))
  }

  /**
   * Bringing the copy `to` up to date with the copy `from`, both `{ account,
   * path }`, as a line for a terminal: a browser may not talk to GitHub or
   * GitLab in git's own way, so this app cannot do it itself. `branch` is
   * the default branch of `from`. No token is in it.
   */
  updateCommand(from, to, branch) {
    return core(() => this.replica.repo_update_command(JSON.stringify(from), JSON.stringify(to), branch))
  }

  /**
   * What the providers said when they were last read in this browser:
   * `[{ account, login, at, cut, repos }]`, for the accounts that are still
   * there. Nothing after signing out, or for another mysync account.
   */
  cache() {
    try {
      return JSON.parse(this.replica.open_repo_cache(loadRepoCache()))
    } catch {
      return []
    }
  }

  /** Keeps what the providers said, sealed with the account's key. */
  keep(cached) {
    try {
      saveRepoCache(this.replica.seal_repo_cache(JSON.stringify(cached)))
    } catch {}
  }
}
