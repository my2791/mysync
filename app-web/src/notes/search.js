// Searches: a tree of conditions on a note's title, text and tags, and on how
// many tags it has and how long its title is.
//
//   group:     { kind: 'group', op: 'and' | 'or', not, items: [group | condition] }
//   condition: { kind: 'cond', field: 'any' | 'title' | 'content' | 'tag', not, value }
//   counting:  { kind: 'cond', field: 'tagcount' | 'titlelength', cmp: 'eq' | 'lt' | 'gt' | 'le' | 'ge', not, value }
//              where the value is a whole number, as text
//
// This is only the form (query.js, which the books share); what a search
// finds is decided in the core (notes.rs).

import { COMPARISONS, createQueryBuilder, newCondition, newGroup } from '../query.js'

export { COMPARISONS, newCondition, newGroup }
export const FIELDS = [['any', 'Anywhere'], ['title', 'Title'], ['content', 'Content'], ['tag', 'Tag'], ['tagcount', 'Tag count'], ['titlelength', 'Title length']]
/** The fields that compare a number, each with what the number counts. */
export const COUNTS = { tagcount: 'Number of tags', titlelength: 'Number of characters' }

/**
 * The form a search is put together in.
 * @param {{ tags: () => string[], onChange: () => void }} options
 */
export function createSearchBuilder({ tags, onChange }) {
  return createQueryBuilder({
    fields: FIELDS,
    counts: COUNTS,
    choices: { tag: { label: 'Tag', choose: 'Choose a tag…', none: 'No tags yet', options: () => tags().map((tag) => [tag, `#${tag}`]) } },
    things: 'notes',
    onChange,
  })
}
