// The accounts with GitHub and GitLab on this device: the same replica and
// sync as the notes app (notes.js), with what the core knows about
// repositories on top. The repositories themselves are not kept: they are
// asked of the providers, straight from this browser. The core writes each
// request and reads each answer, and a token never leaves it but in a
// request to the provider it is for.

import { core, send } from '../api.js'
import { Synced } from '../sync.js'

// 50 repositories come at a time; an account with more than this many has
// the rest left out, and the screen says so.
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
   */
  async load(id) {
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
    }
    return { login, repos, cut: true }
  }

  /**
   * Every repository by name, with how its copies compare; `loaded` is
   * `[{ account, repos }]`, the accounts that could be read.
   */
  overview(loaded) {
    return JSON.parse(this.replica.repo_overview(JSON.stringify(loaded)))
  }
}
