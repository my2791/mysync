// The one menu of the mysync apps: Notes, Passwords, Tasks, Contacts, Books, Recipes, Repos, Files, Finance, Account. Every app and
// the account page show this same one. The apps are folders of one site,
// side by side.

import { h } from './dom.js'

const pages = [
  ['notes', 'Notes'],
  ['vault', 'Passwords'],
  ['tasks', 'Tasks'],
  ['contacts', 'Contacts'],
  ['books', 'Books'],
  ['recipes', 'Recipes'],
  ['repos', 'Repos'],
  ['files', 'Files'],
  ['finance', 'Finance'],
  ['account', 'Account'],
]

/**
 * The one place for the account in an app's settings: the way to the
 * account page, where the password, two-step sign-in and signing out are.
 */
export function accountSetting() {
  return [
    h('div.option', {}, h('span', {}, h('strong', {}, 'Account'), h('span.hint', {}, 'Theme, password, two-step sign-in and sign-out for all apps.'))),
    h('a.button', { href: '../account/' }, 'Open the account page'),
  ]
}

/** `here` is the page that shows the menu: 'notes', 'vault', 'tasks', 'contacts', 'books', 'recipes', 'repos', 'files', 'finance' or 'account'. */
export function appMenu(here) {
  return h('nav.apps', { 'aria-label': 'mysync' },
    pages.map(([id, name]) => h('a', { href: `../${id}/`, 'aria-current': id === here && 'page' }, name)),
  )
}
