import { attachments, tidyAttachments } from '../attachments.js'
import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { h } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { saveSession, setUnsent } from '../storage.js'
import { claimTab, releaseTab } from '../tab.js'
import { updateNotice } from '../update.js'
import { Contacts, readVcards } from './contacts.js'

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December']

/** A birthday as it is read: "10 December 1815", or "10 December" when the year is not known. */
function birthdayText(day) {
  const [, year, month, date] = /^(\d{4}|-)-(\d\d)-(\d\d)$/.exec(day) || []
  if (!month) return day
  return `${Number(date)} ${MONTHS[Number(month) - 1]}${year === '-' ? '' : ` ${Number(year)}`}`
}

/** An address on its lines, the way it goes on an envelope. */
const addressLines = (address) =>
  [address.street, [address.postcode, address.city].filter(Boolean).join(' '), address.region, address.country].filter(Boolean).join('\n')

/** Only web addresses are opened; one typed without a scheme is taken as https. */
function webLink(url) {
  if (/^https?:\/\//i.test(url)) return url
  return /^[a-z][a-z0-9+.-]*:/i.test(url) || /\s/.test(url) ? null : `https://${url}`
}

function showSignIn(last, notice = '') {
  show(signInForm({
    here: 'contacts',
    title: 'mycontacts',
    intro: 'Your contacts, kept in your mysync account. Sign in with the same server, username and password as for your notes.',
    last,
    notice,
    async enter(server, username, password, code) {
      const session = await signIn(server, username, password, code)
      saveSession(session)
      await openContacts(session)
    },
  }))
}

async function openContacts(session) {
  const { records, model: contacts } = await openStored(Contacts, session, 'mycontacts', 'contacts')

  let openId = null
  let inBin = false
  /** While a contact is being written: `{ id }`, the id null for a new one. */
  let editing = null
  contacts.hasDraft = () => editing?.changed?.() ?? false
  // A contact that is being typed and not yet saved counts as unsent too, so
  // that signing out elsewhere on the site warns about it.
  const tellUnsent = () => setUnsent('mycontacts', contacts.unsent + (editing?.changed?.() ? 1 : 0))

  const status = statusButton(contacts)
  const search = h('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search contacts', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', oninput: () => renderList() })
  const list = h('ul.notes')
  const banner = h('div.banner.hidden')
  const toast = h('div.toast.hidden', { role: 'status' })
  const body = h('div.contact')
  const editButton = h('button', { type: 'button', onclick: () => edit(openId) }, 'Edit')
  const historyButton = h('button', { type: 'button', onclick: () => showHistory() }, 'History')
  const deleteButton = h('button.danger', { type: 'button', onclick: () => deleteOpen() }, 'Delete')
  const empty = h('div.empty', {}, h('p', {}, 'No contact selected.'), h('button.primary', { type: 'button', onclick: () => edit(null) }, 'New contact'))
  const pane = h('main.pane', {},
    h('header.bar', {},
      h('button.back', { type: 'button', 'aria-label': 'Back to the list', onclick: () => select(null) }, '‹ Contacts'),
      h('span.spacer'),
      editButton,
      historyButton,
      deleteButton,
    ),
    banner,
    body,
  )
  const shell = h('div.shell', {},
    h('aside.sidebar', {},
      updateNotice('mycontacts', async () => { if (editing) stopEditing(); await contacts.writes }),
      h('header.bar', {}, search, h('button.primary', { type: 'button', onclick: () => edit(null) }, 'New contact')),
      list,
      appMenu('contacts'),
      h('footer.bar', {}, status, h('span.spacer'), h('button.link', { type: 'button', onclick: () => showSettings() }, 'Settings')),
    ),
    pane,
    empty,
    toast,
  )

  /** What tells one contact from another of the same name in the list. */
  const under = (contact) => {
    const named = contact.given || contact.family
    return (named && contact.company) || contact.phones[0]?.value || contact.emails[0]?.value || ' '
  }

  function renderList() {
    const shown = inBin ? contacts.contactBin() : contacts.contacts(search.value)
    const binned = inBin ? shown.length : contacts.contactBin().length
    const items = shown.map((contact) =>
      h('li', { class: contact.id === openId ? 'selected' : '' },
        h('button', { type: 'button', onclick: () => select(contact.id) },
          h('span.title', {}, contact.conflictOf && h('span.badge', {}, 'Conflict copy'), contact.title, contact.me && h('span.badge.me', {}, 'Me')),
          h('span.meta', {}, contact.unsent && h('span.unsent', { title: 'Not yet on the server' }, '● '), under(contact)),
        ),
      ),
    )
    if (inBin) {
      items.unshift(h('li.bin-head', {}, h('strong', {}, 'Bin'), h('span.spacer'),
        h('button', { type: 'button', onclick: () => { inBin = false; select(null) } }, 'All contacts'),
        h('button.danger', { type: 'button', disabled: !shown.length, onclick: () => emptyBin() }, 'Empty bin')))
    }
    if (!shown.length) items.push(h('li.none', {}, inBin ? 'The bin is empty.' : search.value.trim() ? 'No contact matches.' : contacts.fetching ? 'Fetching your contacts…' : 'No contacts yet.'))
    if (!inBin && binned) items.push(h('li.more', {}, h('button', { type: 'button', onclick: () => { inBin = true; search.value = ''; select(null) } }, `Bin (${binned})`)))
    list.replaceChildren(...items)
  }

  function renderBanner() {
    const contact = contacts.contact(openId)
    const viewing = !!contact && !editing
    editButton.classList.toggle('hidden', !viewing || !!contact.trashedAt)
    historyButton.classList.toggle('hidden', !viewing)
    deleteButton.classList.toggle('hidden', !viewing || !!contact.trashedAt)
    banner.classList.toggle('hidden', !contact || (!contact.conflictOf && !contact.trashedAt))
    if (contact?.trashedAt) {
      banner.replaceChildren(h('strong', {}, 'In the bin. '), 'This contact was deleted; it is kept until the bin is emptied. ',
        h('button.link', { type: 'button', onclick: () => restoreOpen() }, 'Restore'))
    } else if (contact?.conflictOf) {
      const original = contacts.contact(contact.conflictOf)
      banner.replaceChildren(
        h('strong', {}, 'Conflict copy. '),
        'This contact was changed on two devices at once and the changes could not be combined. This is the version from this device; ',
        original ? h('button.link', { type: 'button', onclick: () => select(original.id) }, `“${original.title}”`) : 'the other contact',
        ' has the other one. Keep the one that is right, then delete the other.',
      )
    }
  }

  /** One line of a contact: what it is, its value, and what can be done with it. */
  const row = (label, value, ...actions) => h('div.row', {}, h('div.cell', {}, h('span.label', {}, label), value), ...actions)
  const copyButton = (what, text) => h('button', { type: 'button', 'aria-label': `Copy ${what}`, onclick: () => copy(what, text) }, 'Copy')

  /** The fields of a contact, to read: used for the open contact and for a version from its history. */
  function fields(contact) {
    const rows = []
    const work = [contact.job, contact.company !== contact.title && contact.company].filter(Boolean).join(', ')
    if (work) rows.push(row('Work', h('span.value', {}, work)))
    if (contact.nickname) rows.push(row('Nickname', h('span.value', {}, contact.nickname)))
    for (const phone of contact.phones) {
      rows.push(row(phone.label || 'Phone', h('a.value', { href: `tel:${phone.value.replace(/[^\d+*#]/g, '')}` }, phone.value), copyButton('number', phone.value)))
    }
    for (const email of contact.emails) {
      rows.push(row(email.label ? `${email.label} email` : 'Email', h('a.value', { href: `mailto:${email.value}` }, email.value), copyButton('email address', email.value)))
    }
    for (const address of contact.addresses) {
      const lines = addressLines(address)
      rows.push(row(address.label ? `${address.label} address` : 'Address', h('span.value', {}, lines), copyButton('address', lines)))
    }
    for (const website of contact.websites) {
      const link = webLink(website.value)
      const value = link ? h('a.value', { href: link, target: '_blank', rel: 'noopener noreferrer' }, website.value) : h('span.value', {}, website.value)
      rows.push(row(website.label ? `${website.label} website` : 'Website', value))
    }
    if (contact.birthday) rows.push(row('Birthday', h('span.value', {}, birthdayText(contact.birthday))))
    if (contact.notes) rows.push(row('Notes', h('span.value', {}, contact.notes)))
    if (!rows.length) rows.push(h('p.hint', {}, 'Nothing more is filled in.'))
    return h('div.rows', {}, rows)
  }

  function renderBody() {
    renderBanner()
    if (editing) return
    const contact = contacts.contact(openId)
    if (!contact) return body.replaceChildren()
    // One contact can be the user's own card: it leads the list.
    const mine = !contact.trashedAt && h('p.mine', {},
      h('button.link', { type: 'button', onclick: () => { contacts.setMyContact(contact.id, !contact.me); select(contact.id) } },
        contact.me ? 'This is not me' : 'This is me'))
    const rows = fields(contact)
    rows.append(attachments(contacts, () => contact.id))
    body.replaceChildren(
      h('h2', {}, contact.title, contact.me && h('span.badge.me', {}, 'Me')),
      rows,
      mine,
      h('p.when', {}, `Changed ${new Date(contact.updatedAt).toLocaleString()}`),
    )
  }

  function select(id) {
    if (editing) stopEditing()
    openId = contacts.contact(id) ? id : null
    shell.dataset.open = openId ? 'note' : 'list'
    renderList()
    renderBody()
  }

  /** The form a contact is written in; `id` is null for a new one. */
  function edit(id) {
    if (editing) stopEditing()
    const contact = contacts.contact(id)
    openId = contact ? id : null
    editing = { id: openId }
    inBin = false
    const input = (name, props = {}) => h('input', { type: 'text', name, autocomplete: 'off', spellcheck: 'false', 'data-1p-ignore': true, 'data-lpignore': 'true', value: contact?.[name] ?? '', ...props })
    const given = input('given', { autocapitalize: 'words' })
    const family = input('family', { autocapitalize: 'words' })
    const company = input('company', { autocapitalize: 'words' })
    const job = input('job', { autocapitalize: 'sentences' })
    const middle = input('middle', { autocapitalize: 'words' })
    const nickname = input('nickname', { autocapitalize: 'words' })
    const birthday = input('birthday', { placeholder: '1990-05-17, or --05-17 without the year', inputmode: 'text', autocapitalize: 'none' })
    const notes = h('textarea', { name: 'notes', rows: '4' }, contact?.notes ?? '')
    const message = h('p.message', { role: 'status' })

    const labels = h('datalist', { id: 'labels' }, ['mobile', 'home', 'work', 'main', 'other'].map((label) => h('option', { value: label })))
    const labelInput = (what, value) => h('input.kind', { type: 'text', list: 'labels', 'aria-label': `What this ${what} is`, placeholder: 'Label', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', value })
    /**
     * A list that grows: phone numbers, email addresses and so on. `line`
     * builds the inputs of one entry and returns `[elements, read]`.
     */
    const many = (name, what, entries, line) => {
      const rows = h('div.many', { 'data-name': name })
      const reads = new Map()
      const add = (entry) => {
        const [elements, read] = line(entry)
        const item = h('div.entry', {}, elements,
          h('button.remove', { type: 'button', 'aria-label': `Remove this ${what}`, onclick: () => { reads.delete(item); item.remove(); tellUnsent() } }, '×'))
        reads.set(item, read)
        rows.append(item)
        return item
      }
      for (const entry of entries) add(entry)
      const more = h('button.link', { type: 'button', onclick: () => add({}).querySelector('input:not(.kind), textarea')?.focus() }, `Add ${what}`)
      return { block: h('div.group', {}, rows, more), read: () => [...reads.values()].map((read) => read()) }
    }
    const simple = (what, props) => (entry) => {
      const label = labelInput(what, entry.label ?? '')
      const value = h('input.value', { type: 'text', 'aria-label': what[0].toUpperCase() + what.slice(1), autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', 'data-1p-ignore': true, 'data-lpignore': 'true', value: entry.value ?? '', ...props })
      return [[label, value], () => ({ label: label.value, value: value.value })]
    }
    const phones = many('phones', 'phone number', contact?.phones ?? [], simple('phone number', { inputmode: 'tel', placeholder: 'Number' }))
    const emails = many('emails', 'email address', contact?.emails ?? [], simple('email address', { inputmode: 'email', placeholder: 'Email address' }))
    const websites = many('websites', 'website', contact?.websites ?? [], simple('website', { inputmode: 'url', placeholder: 'example.org' }))
    const addresses = many('addresses', 'address', contact?.addresses ?? [], (entry) => {
      const label = labelInput('address', entry.label ?? '')
      const part = (name, placeholder) => h('input', { type: 'text', 'data-part': name, 'aria-label': placeholder, placeholder, autocomplete: 'off', autocapitalize: 'words', spellcheck: 'false', value: entry[name] ?? '' })
      const street = h('textarea', { 'data-part': 'street', rows: '2', 'aria-label': 'Street', placeholder: 'Street', autocomplete: 'off', spellcheck: 'false' }, entry.street ?? '')
      const parts = { city: part('city', 'City'), region: part('region', 'State or region'), postcode: part('postcode', 'Postcode'), country: part('country', 'Country') }
      const read = () => ({ label: label.value, street: street.value, city: parts.city.value, region: parts.region.value, postcode: parts.postcode.value, country: parts.country.value })
      return [[label, h('div.address', {}, street, parts.postcode, parts.city, parts.region, parts.country)], read]
    })

    const typed = () => ({
      given: given.value, family: family.value, middle: middle.value, nickname: nickname.value, company: company.value, job: job.value,
      phones: phones.read(), emails: emails.read(), websites: websites.read(), addresses: addresses.read(),
      birthday: birthday.value, notes: notes.value,
    })
    // An entry with nothing typed in it is no change.
    const filled = (values) => JSON.stringify({
      ...values,
      phones: values.phones.filter((entry) => entry.value.trim()),
      emails: values.emails.filter((entry) => entry.value.trim()),
      websites: values.websites.filter((entry) => entry.value.trim()),
      addresses: values.addresses.filter(({ label, ...parts }) => Object.values(parts).some((part) => part.trim())),
    })
    const before = filled(typed())
    editing.changed = () => filled(typed()) !== before
    // Writes what is in the form. `forced` is for when the form is about to
    // go without the user's say (the page closes, the site is signed out):
    // then a birthday that cannot be read is kept in the notes instead of
    // holding everything else back.
    editing.save = (forced = false) => {
      let values = typed()
      try {
        return contacts.saveContact(editing.id, values)
      } catch (error) {
        if (!forced || !values.birthday.trim()) throw error
        values = { ...values, birthday: '', notes: `${values.notes}\n\nBirthday, as typed: ${values.birthday}`.trim() }
        return contacts.saveContact(editing.id, values)
      }
    }
    const onsubmit = (event) => {
      event.preventDefault()
      try {
        const saved = editing.save()
        editing = null
        select(saved)
      } catch (error) {
        message.textContent = error?.message || String(error)
      }
    }
    const cancel = () => {
      if (editing.changed() && !confirm('Discard what you typed?')) return
      editing = null
      tellUnsent()
      select(openId)
    }
    shell.dataset.open = 'note'
    renderList()
    renderBanner()
    body.replaceChildren(
      h('form.edit', { onsubmit, autocomplete: 'off', oninput: tellUnsent, onclick: tellUnsent },
        labels,
        h('h2', {}, contact ? 'Edit contact' : 'New contact'),
        h('div.pair', {}, h('label', {}, 'First name', given), h('label', {}, 'Last name', family)),
        h('div.pair', {}, h('label', {}, 'Company', company), h('label', {}, 'Job title', job)),
        h('fieldset', {}, h('legend', {}, 'Phone'), phones.block),
        h('fieldset', {}, h('legend', {}, 'Email'), emails.block),
        h('fieldset', {}, h('legend', {}, 'Address'), addresses.block),
        h('fieldset', {}, h('legend', {}, 'Website'), websites.block),
        h('div.pair', {}, h('label', {}, 'Middle name', middle), h('label', {}, 'Nickname', nickname)),
        h('label', {}, 'Birthday', birthday),
        h('label', {}, 'Notes', notes),
        message,
        h('div.actions', {}, h('button', { type: 'button', onclick: cancel }, 'Cancel'), h('button.primary', { type: 'submit' }, 'Save')),
      ),
    )
    given.focus()
  }

  /** Leaves the form; what was typed is kept, as an edit must never be lost. */
  function stopEditing() {
    const form = editing
    if (form?.changed()) {
      try {
        openId = form.save(true)
      } catch {}
    }
    editing = null
    tellUnsent()
  }

  function deleteOpen() {
    const contact = contacts.contact(openId)
    if (!contact) return
    contacts.trashContact(openId)
    say(`“${contact.title}” is in the bin.`)
    select(null)
  }

  function restoreOpen() {
    contacts.restoreContact(openId)
    inBin = false
    select(openId)
  }

  function emptyBin() {
    const n = contacts.contactBin().length
    if (!n || !confirm(`Delete ${howMany(n)} for good?\n\nThis cannot be undone.`)) return
    contacts.emptyContactBin()
    inBin = false
    select(null)
    say(`${howMany(n)} deleted for good.`)
  }

  async function copy(what, text) {
    try {
      await navigator.clipboard.writeText(text)
    } catch (error) {
      say(`Copying did not work (${error?.message || error}).`)
      return
    }
    say(`${what[0].toUpperCase() + what.slice(1)} copied.`)
  }

  async function showHistory() {
    const id = openId
    if (!id) return
    const dialog = h('dialog.history')
    const close = () => dialog.remove()
    dialog.append(h('header.bar', {}, h('strong', {}, 'History'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')), h('p.hint', {}, 'Loading…'))
    shell.append(dialog)
    dialog.showModal()
    dialog.addEventListener('close', close)
    try {
      const versions = await contacts.contactHistory(id)
      const preview = h('div.preview')
      const restore = h('button.primary', { type: 'button', disabled: true }, 'Restore this version')
      let chosen = null
      restore.addEventListener('click', () => {
        if (!chosen || openId !== id) return
        contacts.revertContact(id, chosen)
        close()
        select(id)
        say('The contact is as it was in that version.')
      })
      const items = versions.map((version) =>
        h('li', {},
          h('button', { type: 'button', onclick: (event) => {
            chosen = version.contact
            preview.replaceChildren(
              ...(version.contact
                ? [h('div.title', {}, version.contact.title), fields(version.contact)]
                : [h('p.hint', {}, version.deleted ? 'The contact was deleted here.' : 'This version cannot be read.')]),
            )
            restore.disabled = !version.contact
            for (const item of items) item.classList.toggle('selected', item === event.currentTarget.parentElement)
          } }, h('span', {}, new Date(version.at).toLocaleString()), h('span.what', {}, version.what)),
        ),
      )
      dialog.lastChild.replaceWith(
        versions.length
          ? h('div.versions', {}, h('ul', {}, items), h('div.detail', {}, preview, restore))
          : h('p.hint', {}, 'This contact has not reached the server yet.'),
      )
    } catch (error) {
      dialog.lastChild.textContent = `The history could not be loaded: ${error.message}`
    }
  }

  function showSettings() {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const picker = h('input.hidden', { type: 'file', 'aria-label': 'File of contacts', accept: '.vcf,.vcard,text/vcard,text/x-vcard', onchange: () => { const [file] = picker.files; close(); if (file) showImport(file) } })
    dialog.append(
      picker,
      h('header.bar', {}, h('strong', {}, 'Settings'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')),
      h('div.body', {},
        h('div.option', {}, h('span', {}, h('strong', {}, 'Import contacts'), h('span.hint', {}, 'A vCard file (.vcf), as the address books of iPhone, Mac, Google and others export them. Photos are left out.'))),
        h('button', { type: 'button', onclick: () => picker.click() }, 'Choose a file…'),
        h('div.option', {}, h('span', {}, h('strong', {}, 'Export all contacts'), h('span.hint', {}, 'A vCard file (.vcf) that other address books can read. It is not encrypted.'))),
        h('button', { type: 'button', onclick: () => { close(); exportContacts() } }, 'Export…'),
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

  /** Reads a file of contacts, says what is in it, and imports it once that is confirmed. */
  async function showImport(file) {
    const dialog = h('dialog.settings')
    const close = () => dialog.remove()
    const content = h('div.body', {}, h('p.hint', {}, 'Reading the file…'))
    dialog.append(h('header.bar', {}, h('strong', {}, 'Import contacts'), h('span.spacer'), h('button', { type: 'button', onclick: close }, 'Close')), content)
    shell.append(dialog)
    dialog.addEventListener('close', close)
    dialog.showModal()
    let read
    try {
      read = readVcards(new Uint8Array(await file.arrayBuffer()))
    } catch (error) {
      content.replaceChildren(h('p.message', {}, error?.message || String(error)))
      return
    }
    const summary = contacts.contactImportSummary(read)
    const go = h('button.primary', { type: 'button', disabled: !summary.fresh, onclick: () => {
      const added = contacts.importContacts(read)
      read.free()
      close()
      renderList()
      say(`${howMany(added)} imported.`)
    } }, summary.action)
    content.replaceChildren(
      h('p', {}, summary.headline),
      summary.facts.length ? h('ul.import-facts', {}, summary.facts.map((fact) => h('li', {}, fact))) : null,
      go,
    )
  }

  function exportContacts() {
    const n = contacts.contacts().length
    const file = new Blob([contacts.exportVcf()], { type: 'text/vcard' })
    const link = h('a', { href: URL.createObjectURL(file), download: `mycontacts-${new Date().toISOString().slice(0, 10)}.vcf` })
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 60000)
    say(`Exported ${howMany(n)}. The file is not encrypted.`)
  }

  let toastTimer = null
  function say(text) {
    toast.textContent = text
    toast.classList.remove('hidden')
    clearTimeout(toastTimer)
    toastTimer = setTimeout(() => toast.classList.add('hidden'), 8000)
  }

  /** Stops the work on the contacts and waits until all of it is stored. */
  async function shut() {
    if (editing) stopEditing()
    contacts.stop()
    releaseTab()
    await contacts.writes
    records.close()
  }

  contacts.addEventListener('change', () => { renderList(); tellUnsent() })
  contacts.addEventListener('status', () => tellUnsent())
  contacts.addEventListener('fetching', () => renderList())
  contacts.addEventListener('synced', ({ detail: outcome }) => {
    if (openId && !contacts.contact(openId)) {
      // Deleted on another device.
      editing = null
      select(null)
    } else {
      renderList()
      if (!editing && outcome.changed.includes(openId)) renderBody()
    }
    if (outcome.contact_notice) say(outcome.contact_notice)
  })
  contacts.addEventListener('signedout', async () => {
    // The session ended on the server, as it does when the password is
    // changed. The contacts stay in this browser, unsent changes included,
    // and sync again after signing in.
    await shut()
    leaveSignedOut('mycontacts', session)
  })
  window.addEventListener('pagehide', () => editing && stopEditing())

  claimTab(session, async () => {
    await shut()
    showTakenOver('mycontacts')
  }, 'mycontacts')

  show(shell)
  select(null)
  tidyAttachments(contacts)
  contacts.start()
  // For tests and for debugging in the console.
  window.mycontacts = { contacts }
}

const howMany = (n) => `${n} contact${n === 1 ? '' : 's'}`

startApp({ app: 'mycontacts', open: openContacts, signIn: showSignIn })
