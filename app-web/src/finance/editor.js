import { h } from '../dom.js'
import { button, currencies, day, dialog, select } from './controls.js'

export function edit(replica, changed, base, type, row) {
  const d = dialog((row ? 'Edit ' : 'Add ') + (type === 'Rate' ? 'exchange rate' : type.toLowerCase()))
  const e = row?.entry || {}
  const rate = type === 'Rate'
  const stock = type === 'Investment'
  const payment = type === 'Payment'
  const form = h('form', { autocomplete: 'off' })
  const error = h('p.message', { role: 'status' })
  const input = (value, props = {}) => h('input', { value, required: true, ...props })
  const field = (name, control) => h('label', {}, name, control)
  const number = (value) => input(value, { type: 'number', step: 'any', min: 0, inputmode: 'decimal' })
  const name = input(e.name, { maxlength: 100 })
  const kind = select(['Expense', 'Income'], e.kind, 'Direction')
  const symbol = input(e.symbol, { required: false, maxlength: 50 })
  const units = number(e.units)
  const amount = number(e.amount)
  const date = input(e.date || day(), { type: 'date' })
  const repeat = select(['Once', 'Weekly', 'Monthly', 'Quarterly', 'Yearly'], e.repeat, 'Frequency')
  const current = e.currency || (rate ? 'USD' : base)
  const codes = currencies.filter((x) => !rate || x !== 'CHF')
  // The originating device may offer currencies this browser doesn't list.
  if (!codes.includes(current)) codes.push(current)
  const currency = select(codes, current, 'Currency')
  if (payment) form.append(field('Direction', kind))
  if (!rate) form.append(field('Name', name))
  if (stock) form.append(h('.pair', {}, field('Ticker (optional)', symbol), field('Units', units)))
  form.append(
    h(
      '.pair',
      {},
      field('Currency', currency),
      field(rate ? 'CHF per unit' : stock ? 'Unit price' : payment ? 'Amount' : 'Cash balance', amount),
    ),
  )
  if (payment) form.append(h('.pair', {}, field('First date', date), field('Frequency', repeat)))
  if (stock || rate) {
    const key = input('', { type: 'password', autocomplete: 'off', required: false })
    const hint = h(
      'p.hint',
      {},
      rate
        ? 'Frankfurter receives the currency pair.'
        : 'Twelve Data receives your ticker and API key. The key is discarded when you close this form.',
    )
    const lookup = button(rate ? 'Fetch exchange rate' : 'Fetch price', async () => {
      const original = amount.value
      const code = currency.value
      const ticker = symbol.value.trim().toUpperCase()
      if (!rate && (!ticker || !key.value.trim())) {
        hint.textContent = 'Enter a ticker and Twelve Data API key, or set the price manually.'
        return
      }
      lookup.disabled = true
      hint.textContent = 'Looking up…'
      try {
        const url = rate
          ? 'https://api.frankfurter.dev/v2/rate/' + code + '/CHF'
          : 'https://api.twelvedata.com/quote?symbol=' + encodeURIComponent(ticker)
        const response = await fetch(url, {
          credentials: 'omit',
          cache: 'no-store',
          redirect: 'error',
          signal: AbortSignal.timeout(12000),
          headers: rate ? {} : { Authorization: 'apikey ' + key.value.trim() },
        })
        const data = await response.json()
        if (original !== amount.value || code !== currency.value || ticker !== symbol.value.trim().toUpperCase())
          throw Error()
        const price = Number(rate ? data.rate : data.close)
        if (
          !response.ok ||
          !Number.isFinite(price) ||
          price <= 0 ||
          (rate ? data.base !== code || data.quote !== 'CHF' : data.currency !== code || data.symbol !== ticker)
        )
          throw Error()
        amount.value = price
        hint.textContent = 'Retrieved ' + (data.date || data.datetime || day()) + '. Review before saving.'
      } catch {
        hint.textContent =
          'No matching quote. Check the currency' + (rate ? '' : ', ticker and API key') + ' or enter a value manually.'
      } finally {
        lookup.disabled = false
      }
    })
    form.append(
      rate
        ? h('.lookup', {}, lookup, hint)
        : h('details', {}, h('summary', {}, 'Look up market price'), field('Twelve Data API key', key), lookup, hint),
    )
  }
  if (type === 'Account') form.append(h('p.hint', {}, 'Exclude investments recorded separately.'))
  const save = h('button.primary', { type: 'submit' }, row ? 'Save changes' : 'Save')
  const remove = button(
    'Delete',
    () => {
      if (!confirm('Delete ' + e.name + '?')) return
      try {
        replica.delete_finance(row.id, row.revision, Date.now())
        changed()
        d.close()
      } catch (err) {
        error.textContent = err.message
      }
    },
    'danger',
  )
  form.append(error, h('.lineup', {}, row ? remove : button('Cancel', () => d.close()), save))
  form.onsubmit = (event) => {
    event.preventDefault()
    const entry = {
      name: rate ? currency.value : name.value.trim(),
      kind: payment ? kind.value : type,
      amount: +amount.value,
      currency: currency.value,
    }
    if (payment) Object.assign(entry, { date: date.value, repeat: repeat.value })
    if (stock) Object.assign(entry, { symbol: symbol.value.trim().toUpperCase(), units: +units.value })
    try {
      replica.save_finance(row?.id || '', row?.revision || '', JSON.stringify(entry), Date.now())
      changed()
      d.close()
    } catch (err) {
      error.textContent = err.message
    }
  }
  d.append(form)
  if (!rate) name.focus()
}
