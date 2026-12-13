// Build the hierarchy once per render. Keep orphaned records reachable during
// paged sync. Concurrent moves can form a cycle even when both moves were valid.
export function hierarchy(items) {
  const byId = new Map(items.map(item => [item.id, item]))
  const parents = new Map()
  for (const item of items) {
    const p = byId.get(item.parent)
    parents.set(item.id, p?.folder && !p.trashed ? p.id : '')
  }
  const checked = new Set()
  for (const item of items) {
    const seen = new Set()
    let id = item.id
    while (id && !checked.has(id)) {
      if (seen.has(id)) { parents.set(id, ''); break }
      seen.add(id)
      id = parents.get(id)
    }
    for (const key of seen) checked.add(key)
  }
  function path(id) {
    const chain = []
    while (id && byId.has(id)) {
      chain.push(byId.get(id))
      id = parents.get(id)
    }
    return chain.reverse()
  }
  const children = new Map()
  for (const item of items) {
    if (item.trashed) continue
    const parent = parents.get(item.id)
    if (!children.has(parent)) children.set(parent, [])
    children.get(parent).push(item)
  }
  const collator = new Intl.Collator(undefined, { numeric: true })
  const order = (a, b) => b.folder - a.folder || collator.compare(a.name, b.name)
  for (const group of children.values()) group.sort(order)
  function visible(expanded) {
    const result = []
    const stack = [{ id: '', depth: -1 }]
    while (stack.length) {
      const { id, depth } = stack.pop()
      if (id) result.push({ item: byId.get(id), depth })
      if (id && !expanded.has(id)) continue
      const group = children.get(id) || []
      for (let i = group.length - 1; i >= 0; i--) stack.push({ id: group[i].id, depth: depth + 1 })
    }
    return result
  }
  return { byId, path, children, visible, order, parents }
}
