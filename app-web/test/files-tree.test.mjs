import { test } from 'node:test'
import assert from 'node:assert/strict'
import { hierarchy } from '../src/files/tree.js'

const folder = (id, parent = '') => ({ id, name: id, parent, folder: true })
test('nested folders open independently and retain their place when moved', () => {
  const items = [folder('A'), folder('B','A'), folder('C','B'), folder('D'),
    { id:'file', name:'file', parent:'C', folder:false }]
  const tree = hierarchy(items)
  const open = new Set(['A','B','C'])
  assert.deepEqual(tree.visible(open).map(x => x.depth), [0,1,2,3,0])
  open.delete('B')
  assert.deepEqual(tree.visible(open).map(x => x.item.id), ['A','B','D'])
  const moved = hierarchy(items.map(x => x.id === 'B' ? folder('B','D') : x))
  assert.deepEqual(moved.path('file').map(x => x.id), ['D','B','C','file'])
})
test('missing, binned and cyclic parents never hide a subtree permanently', () => {
  const tree = hierarchy([folder('A','B'),folder('B','A'),folder('C','gone'),
    { ...folder('bin'), trashed:1 },folder('D','bin')])
  const rows = tree.visible(new Set(tree.byId.keys()))
  assert.deepEqual(rows.map(x => x.item.id).sort(), ['A','B','C','D'])
  assert.equal(tree.path('B').length,2)
})
