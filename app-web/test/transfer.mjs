// Run after building the web core. Exercise the actual WASM bindings with
// separate account keys, without a server or browser.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { randomBytes } from 'node:crypto'
import init, { Replica, read_app_file, read_backup, read_vcards } from '../src/core/mysync_core.js'

await init({ module_or_path: readFileSync(new URL('../src/core/mysync_core_bg.wasm', import.meta.url)) })
const replica = () => new Replica(randomBytes(32).toString('base64url'), '[]')
const source = replica()
const dest = replica()
const bytes = text => new TextEncoder().encode(text)
const id = source.create_note('First', 'text', '["tag"]', 1)
source.create_note('Second', '[[' + id + ']]', '[]', 2)
source.save_view('', 'Work', '{}', 3)
source.set_setting('typingAssistance', 'false', 4)
const notes = read_backup(source.export_zip(), 5)
assert.equal(dest.import_notes(notes), 4)
assert.equal(dest.import_notes(notes), 0)
assert.equal(JSON.parse(dest.notes())[0].text, '[[' + id + ']]\n')
notes.free()

const contact = source.save_contact('', JSON.stringify({ given: 'Ada' }), 1)
source.set_my_contact(contact, true, 2)
const cards = read_vcards(bytes(source.export_contacts_vcf()))
assert.equal(dest.import_contacts(cards, 10), 1)
assert.equal(dest.export_contacts_vcf(), source.export_contacts_vcf())
cards.free()

const list = source.save_task_list('', 'Work', 1)
const first = source.save_task('', JSON.stringify({ title: 'First', list }), 2)
source.save_task('', JSON.stringify({ title: 'Second', after: [first] }), 3)
source.save_login('', JSON.stringify({ name: 'Test', password: 'sample credential' }), 4)
source.save_repo_account('', JSON.stringify({ name: 'Host', host: '', provider: 'github', token: 'sample token' }), 5)
const password = 'a separate example file password'
for (const app of ['tasks', 'vault', 'repos']) {
  const contents = app === 'tasks' ? bytes(source.export_tasks_json()) : source.export_protected(app, password, password)
  const file = read_app_file(app, contents, password, 10)
  const expected = app === 'tasks' ? 3 : 1
  assert.equal(JSON.parse(dest.app_file_summary(file)).fresh, expected)
  assert.equal(dest.import_app_file(file), expected)
  assert.equal(dest.import_app_file(file), 0)
  file.free()
}
assert.equal(dest.export_tasks_json(), source.export_tasks_json())
assert.equal(dest.export_logins_csv(), source.export_logins_csv())
assert.equal(dest.repo_accounts(), source.repo_accounts())
source.free()
dest.free()
