import { h } from '../dom.js'

export const button = (text, onclick, style = '') =>
  h(style ? 'button.' + style : 'button', { type: 'button', onclick }, text)
export function day(offset = 0) {
  const d = new Date()
  d.setDate(d.getDate() + offset)
  return new Date(d - d.getTimezoneOffset() * 60000).toISOString().slice(0, 10)
}
export function dialog(title) {
  const d = h('dialog.financeDialog')
  d.append(
    h(
      '.lineup',
      {},
      h('h2', {}, title),
      button('×', () => d.close(), 'close'),
    ),
  )
  d.onclose = () => d.remove()
  document.getElementById('app').append(d)
  d.showModal()
  return d
}
export const currencies = [
  ...new Set(['CHF', 'EUR', 'USD', 'GBP', 'JPY', 'CAD', 'AUD', ...(Intl.supportedValuesOf?.('currency') || [])]),
]
export const select = (items, value, label, onChange) =>
  h(
    'select',
    { 'aria-label': label, onchange: (e) => onChange?.(e.target.value) },
    items.map((x) => h('option', { selected: x === value }, x)),
  )
