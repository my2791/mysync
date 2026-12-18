// The form a search is put together in: a tree of conditions, the same for
// the notes and for the books, over the fields each of them has.
//
//   group:     { kind: 'group', op: 'and' | 'or', not, items: [group | condition] }
//   condition: { kind: 'cond', field, not, value }
//   counting:  { kind: 'cond', field, cmp: 'eq' | 'lt' | 'gt' | 'le' | 'ge', not, value }
//              where the value is a whole number, as text
//
// This is only the form; what a search finds is decided in the core.

import { h } from './dom.js'

export const COMPARISONS = [['eq', '=', 'Exactly'], ['lt', '<', 'Fewer than'], ['gt', '>', 'More than'], ['le', '≤', 'At most'], ['ge', '≥', 'At least']]

/** How deep the core reads a search, of the notes (notes.rs) and of the books (books/search.rs). */
const DEPTH = 8

export const newCondition = () => ({ kind: 'cond', field: 'any', not: false, value: '' })
export const newGroup = () => ({ kind: 'group', op: 'and', not: false, items: [newCondition()] })

/**
 * The form a search is put together in.
 * @param {object} options
 * @param {[string, string][]} options.fields what a line can look at, each with its name
 * @param {Record<string, string>} options.counts the fields that compare a number, each with what the number counts
 * @param {string[]} options.halves those of them whose number may have a half in it: "3.5"
 * @param {Record<string, { label: string, choose: string, none: string, options: () => [string, string][] }>} options.choices
 *   the fields whose value is chosen from a list: what the list is called, what it says while nothing is
 *   chosen and when it is empty, and its entries, each with its name
 * @param {string} options.things what is searched, in a word: "notes"
 * @param {number} options.depth how deep the core reads a search: the outermost group is at 0, and what
 *   is deeper than this it does not take. A group is only offered where a line still fits into it.
 * @param {() => void} options.onChange
 */
export function createQueryBuilder({ fields, counts = {}, halves = [], choices = {}, things, depth = DEPTH, onChange }) {
  let query = newGroup()
  const element = h('div.query')

  const structure = (change) => () => {
    change()
    render()
    onChange()
  }
  const notButton = (node) =>
    h('button.q-not', { type: 'button', 'aria-pressed': String(node.not), title: `Match the ${things} this does not match`, onclick: structure(() => { node.not = !node.not }) }, 'NOT')
  const removeButton = (node, parent) =>
    h('button.q-remove', { type: 'button', 'aria-label': 'Remove', title: 'Remove', onclick: structure(() => { parent.items.splice(parent.items.indexOf(node), 1) }) }, '×')

  function condition(node, parent) {
    const field = h('select', { 'aria-label': 'Where to look', onchange: structure(() => {
      node.field = field.value
      node.value = ''
      if (field.value in counts) node.cmp = 'eq'
      else delete node.cmp
    }) },
      fields.map(([value, label]) => h('option', { value, selected: value === node.field }, label)))
    let value
    let comparison
    if (node.field in counts) {
      comparison = h('select.q-cmp', { 'aria-label': 'How to compare', onchange: () => { node.cmp = comparison.value; onChange() } },
        COMPARISONS.map(([cmp, sign, title]) => h('option', { value: cmp, title, selected: cmp === (node.cmp ?? 'eq') }, sign)))
      const half = halves.includes(node.field)
      value = h('input.q-value', {
        type: 'text', inputmode: half ? 'decimal' : 'numeric', pattern: half ? '[0-9]*[.,]?[0-9]*' : '[0-9]*', value: node.value, placeholder: 'Number', 'aria-label': counts[node.field], autocomplete: 'off',
        oninput: () => {
          // Only digits, and one point where a half can be written: anything else would make the line say nothing.
          const digits = half
            ? value.value.replace(/[^\d.,]/g, '').replace(',', '.').replace(/[.,]/g, (point, at, all) => (all.indexOf('.') === at ? '.' : ''))
            : value.value.replace(/\D/g, '')
          if (digits !== value.value) value.value = digits
          node.value = digits
          onChange()
        },
      })
    } else if (node.field in choices) {
      const choice = choices[node.field]
      const known = choice.options()
      if (node.value && !known.some(([option]) => option === node.value)) known.unshift([node.value, node.value])
      value = h('select.q-value', { 'aria-label': choice.label, onchange: () => { node.value = value.value; onChange() } },
        h('option', { value: '', selected: !node.value }, known.length ? choice.choose : choice.none),
        known.map(([option, label]) => h('option', { value: option, selected: option === node.value }, label)))
    } else {
      value = h('input.q-value', {
        type: 'text', value: node.value, placeholder: 'Text', 'aria-label': 'Text to find',
        autocapitalize: 'none', autocomplete: 'off', autocorrect: 'off', spellcheck: 'false',
        oninput: () => { node.value = value.value; onChange() },
      })
    }
    return h('div.q-cond', {}, notButton(node), field, comparison, value, removeButton(node, parent))
  }

  /** A group, `at` groups down from the outermost one, which is at 0. */
  function group(node, parent, at = 0) {
    const choice = (op) =>
      h('button', { type: 'button', 'aria-pressed': String(node.op === op), title: op === 'and' ? 'Every line below must match' : 'One of the lines below must match', onclick: structure(() => { node.op = op }) }, op.toUpperCase())
    return h(parent ? 'div.q-group.nested' : 'div.q-group', {},
      h('div.q-head', {},
        parent && notButton(node),
        h('span.q-op', { role: 'group', 'aria-label': 'How the lines combine' }, choice('and'), choice('or')),
        h('span.spacer'),
        parent && removeButton(node, parent),
      ),
      node.items.map((item) => (item.kind === 'group' ? group(item, node, at + 1) : condition(item, node))),
      h('div.q-add', {},
        h('button.link', { type: 'button', onclick: structure(() => { node.items.push(newCondition()) }) }, '+ Condition'),
        // No deeper than a line in the new group would still be read.
        at + 2 <= depth && h('button.link', { type: 'button', onclick: structure(() => { node.items.push(newGroup()) }) }, '+ Group'),
      ),
    )
  }

  function render() {
    element.replaceChildren(group(query, null))
  }
  render()

  return {
    element,
    get query() {
      return query
    },
    /** Starts over with this search, or with an empty one. */
    open(next) {
      query = next ? structuredClone(next) : newGroup()
      render()
    },
    focus() {
      element.querySelector('.q-value')?.focus()
    },
  }
}
