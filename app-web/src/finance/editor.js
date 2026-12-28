import { h } from '../dom.js'
import { button, currencies, day, dialog, select } from './controls.js'

export function edit(replica, changed, base, type, row, records) {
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
  // Keep the original fields when only updating a legacy holding's price.
  const label =
    stock && e.symbol && e.name.toUpperCase() !== e.symbol.toUpperCase() ? e.name + ' (' + e.symbol + ')' : e.name
  const name = input(label, { maxlength: stock ? 300 : 100 })
  const kind = select(['Expense', 'Income'], e.kind, 'Direction')
  const units = number(e.units)
  const amount = number(e.amount)
  const date = input(row ? e.date : day(), { type: 'date', max: payment ? undefined : day() })
  const repeat = select(['Once', 'Weekly', 'Monthly', 'Quarterly', 'Yearly'], e.repeat, 'Frequency')
  const current = e.currency || (rate ? 'USD' : base)
  const codes = currencies.filter((x) => !rate || x !== 'CHF')
  // The originating device may offer currencies this browser doesn't list.
  if (!codes.includes(current)) codes.push(current)
  const currency = select(codes, current, 'Currency')
  if (payment) form.append(field('Direction', kind))
  if (!rate) form.append(field(stock ? 'Name or ticker' : 'Name', name))
  form.append(
    h(
      '.pair',
      {},
      field('Currency', currency),
      field(
        rate
          ? 'CHF per unit'
          : stock
            ? 'Unit price'
            : payment
              ? 'Amount'
              : type === 'Loan'
                ? 'Outstanding balance'
                : 'Cash balance',
        amount,
      ),
    ),
  )
  if (stock) form.append(h('.pair', {}, field('Units', units), field('Price as of', date)))
  else if (payment) form.append(h('.pair', {}, field('First date', date), field('Frequency', repeat)))
  else if (!rate) form.append(field('Balance as of', date))
  const accounts = records.filter((r) => r.entry.kind === 'Account')
  let account
  if (stock) {
    account = h(
      'select',
      {},
      h('option', { value: '' }, 'None'),
      accounts.map(({ id, entry }) => h('option', { value: id, selected: e.account === id }, entry.name)),
    )
    form.append(
      field('Account (optional)', account),
      h('small', {}, 'Link this investment to include it when the whole account is pledged.'),
    )
  }
  let readLoan
  if (type === 'Loan') {
    const terms = e.loan || {}
    const kind = select(['Lombard', 'Mortgage', 'Personal'], terms.kind || 'Lombard', 'Loan type')
    const rate = number(terms.rate)
    const variable = select(['Variable', 'Fixed'], terms.variable === false ? 'Fixed' : 'Variable', 'Rate type')
    const frequency = select(['Monthly', 'Quarterly', 'Yearly'], terms.frequency || 'Monthly', 'Interest frequency')
    const capitalise = h('input', { type: 'checkbox', checked: terms.capitalise })
    const accrued = number(terms.accruedDate ? terms.accrued : '')
    accrued.required = false
    accrued.placeholder = 'Optional'
    const accruedDate = input(terms.accruedDate || day(), { type: 'date', max: day() })
    accrued.oninput = () => {
      accruedDate.disabled = accrued.value === ''
    }
    accrued.oninput()
    const repayment = number(terms.repayment ?? 0)
    const maturity = input(terms.maturity, { type: 'date', required: false })
    const limit = number(terms.limit)
    const maxLtv = number(terms.maxLtv ?? 50)
    const holdings = records.filter((r) => r.entry.kind === 'Investment')
    const selected = new Set(terms.collateral)
    const boxes = new Map()
    function refreshPledges() {
      for (const { id, entry } of holdings) {
        const box = boxes.get(id)
        box.disabled = selected.has(entry.account)
        box.checked = box.disabled || selected.has(id)
      }
    }
    function pledge({ id, entry }) {
      const box = h('input', { type: 'checkbox', checked: selected.has(id) })
      boxes.set(id, box)
      box.onchange = () => {
        if (box.checked) selected.add(id)
        else selected.delete(id)
        refreshPledges()
      }
      const parent = accounts.find((r) => r.id === entry.account)
      const detail =
        parent?.entry.name || (entry.kind === 'Account' ? entry.currency + ' ' + entry.amount + ' cash' : '')
      return h('label.check', {}, box, h('span', {}, entry.name, detail && h('small', {}, ' · ' + detail)))
    }
    const secured = h(
      'fieldset.pledge',
      {},
      h('.pair', {}, field('Credit limit', limit), field('Maximum LTV (%)', maxLtv)),
      h(
        'small',
        {},
        'Loan-to-value is principal divided by pledged assets. Above this percentage, the lender may require repayment or more collateral.',
      ),
      accounts.length > 0 && h('strong', {}, 'Whole accounts'),
      accounts.length > 0 && h('small', {}, 'Includes cash and all linked investments, including future additions.'),
      accounts.map(pledge),
      holdings.length > 0 && h('strong', {}, 'Investments'),
      holdings.map(pledge),
      !accounts.length && !holdings.length && h('p.hint', {}, 'Add an account or investment to pledge.'),
      h('small', {}, 'Select only assets your lender accepts. All count at full value here.'),
    )
    refreshPledges()
    kind.onchange = () => {
      secured.hidden = secured.disabled = kind.value !== 'Lombard'
    }
    kind.onchange()
    form.append(
      h('.pair', {}, field('Accrued interest', accrued), field('Interest as of', accruedDate)),
      h('small', {}, 'Enter unpaid interest separately. Leave blank if already included in the outstanding balance.'),
      field('Loan type', kind),
      secured,
      h('.pair', {}, field('Annual rate (%)', rate), field('Rate type', variable)),
      h('small', {}, 'A variable rate can change. Simulated rate changes apply only to variable loans.'),
      field('Interest frequency', frequency),
      h('label.check', {}, capitalise, 'Capitalise interest when due'),
      h(
        'small',
        {},
        'Add unpaid interest to the loan. Future interest applies to the higher balance. Otherwise, pay from cash.',
      ),
      field('Monthly principal repayment', repayment),
      h(
        'small',
        {},
        'Amount paid towards the borrowed sum each month, excluding interest. Enter 0 for interest-only loans.',
      ),
      field('Maturity (optional)', maturity),
      h('small', {}, 'Record any cash still held in Accounts. Do not duplicate loan payments under Payments.'),
    )
    readLoan = () => ({
      kind: kind.value,
      rate: +rate.value,
      variable: variable.value === 'Variable',
      frequency: frequency.value,
      capitalise: capitalise.checked,
      accrued: +accrued.value,
      accruedDate: accrued.value !== '' ? accruedDate.value : '',
      repayment: +repayment.value,
      maturity: maturity.value,
      limit: secured.disabled ? 0 : +limit.value,
      maxLtv: secured.disabled ? 0 : +maxLtv.value,
      collateral: secured.disabled
        ? []
        : [...accounts, ...holdings]
            .filter(({ id, entry }) => selected.has(id) && !selected.has(entry.account))
            .map((r) => r.id),
    })
  }
  if (rate) {
    const hint = h('p.hint', {}, 'Frankfurter receives the currency pair.')
    const lookup = button('Fetch exchange rate', async () => {
      const original = amount.value
      const code = currency.value
      lookup.disabled = true
      hint.textContent = 'Looking up…'
      try {
        const response = await fetch('https://api.frankfurter.dev/v2/rate/' + code + '/CHF', {
          credentials: 'omit',
          cache: 'no-store',
          redirect: 'error',
          signal: AbortSignal.timeout(12000),
        })
        const data = await response.json()
        if (original !== amount.value || code !== currency.value) throw Error()
        const value = Number(data.rate)
        if (!response.ok || !Number.isFinite(value) || value <= 0 || data.base !== code || data.quote !== 'CHF')
          throw Error()
        amount.value = value
        hint.textContent = 'Retrieved ' + (data.date || day()) + '. Review before saving.'
      } catch {
        hint.textContent = 'No matching rate. Check the currency or enter a value manually.'
      } finally {
        lookup.disabled = false
      }
    })
    form.append(h('.lookup', {}, lookup, hint))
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
    if (readLoan) entry.loan = readLoan()
    if (!rate) entry.date = date.value
    if (payment) entry.repeat = repeat.value
    if (stock) {
      entry.units = +units.value
      entry.account = account.value
      if (e.symbol && name.value === label) Object.assign(entry, { name: e.name, symbol: e.symbol })
    }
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
