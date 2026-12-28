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
  const bank = type === 'Account'
  const amount = bank ? input(e.amount, { type: 'number', step: 'any' }) : number(e.amount)
  const date = input(row ? e.date : day(), { type: 'date', max: payment ? undefined : day() })
  const repeat = select(['Once', 'Weekly', 'Monthly', 'Quarterly', 'Yearly'], e.repeat, 'Frequency')
  const current = e.currency || (rate ? 'USD' : base)
  const codes = currencies.filter((x) => !rate || x !== 'CHF')
  // The originating device may offer currencies this browser doesn't list.
  if (!codes.includes(current)) codes.push(current)
  const currency = select(codes, current, 'Currency')
  const purchaseLabel = input(e.applePay?.label, { required: false, maxlength: 100 })
  if (e.applePay) {
    form.append(
      h('strong', {}, e.name),
      h(
        'small',
        {},
        ['Apple Pay', e.applePay.card, new Date(e.applePay.at).toLocaleString()].filter(Boolean).join(' · '),
      ),
      h('span', {}, e.currency + ' ' + e.amount),
      field('Label', purchaseLabel),
    )
  } else {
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
  }
  const accounts = records.filter((r) => r.entry.kind === 'Account')
  let account
  if (stock || payment) {
    account = h(
      'select',
      {},
      h(
        'option',
        { value: '' },
        payment
          ? accounts.length === 1
            ? 'Automatic · ' + accounts[0].entry.name
            : 'Automatic · Shared cash'
          : 'None',
      ),
      accounts.map(({ id, entry }) => h('option', { value: id, selected: e.account === id }, entry.name)),
    )
    form.append(field('Account (optional)', account))
    if (payment)
      form.append(
        h(
          'small',
          {},
          'Automatic uses your only account, or shared cash if you have several. Income reduces borrowing on the selected account first.',
        ),
      )
  }
  let readLoan, creditRate
  if (bank || type === 'Loan') {
    const terms = e.loan || {}
    const kind = select(['Lombard', 'Mortgage', 'Personal'], terms.kind || 'Lombard', 'Loan type')
    const rate = number(terms.rate ?? (bank ? 0 : undefined))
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
    const loanFields = h(
      'fieldset.loanFields',
      {},
      field(bank ? 'Debit interest rate (%)' : 'Annual rate (%)', rate),
      bank && h('small', {}, 'Annual interest charged on negative cash. When posted, it increases the amount owed.'),
      h('.pair', {}, field('Accrued interest', accrued), field('Interest as of', accruedDate)),
      h('small', {}, 'Enter unpaid interest separately. Leave blank if already included in the outstanding balance.'),
      field('Interest frequency', frequency),
      !bank && h('label.check', {}, capitalise, 'Add interest to the loan when due'),
      !bank && h('small', {}, 'Otherwise, interest is paid from cash.'),
      field('Monthly principal repayment', repayment),
      h(
        'small',
        {},
        bank
          ? 'Enter 0 if deposits are your only repayments. An extra repayment uses other cash or investments.'
          : 'Amount paid towards the borrowed sum each month, excluding interest. Enter 0 for interest-only loans.',
      ),
      field('Maturity (optional)', maturity),
      h('small', {}, 'Do not duplicate scheduled repayments under Payments.'),
    )
    if (bank) {
      creditRate = number(e.creditRate || '')
      creditRate.required = false
      creditRate.placeholder = 'Optional'
      const borrowing = h('input', { type: 'checkbox', checked: !!e.loan })
      const refresh = () => {
        borrowing.disabled = +amount.value < 0
        if (borrowing.disabled) borrowing.checked = true
        loanFields.hidden = loanFields.disabled = !borrowing.checked
      }
      borrowing.onchange = amount.oninput = refresh
      refresh()
      form.append(
        h('small', {}, 'Enter cash only. A negative balance is already debt. Do not enter it again under Loans.'),
        field('Credit interest rate (%)', creditRate),
        h('small', {}, 'Annual interest earned on positive cash.'),
        h('label.check', {}, borrowing, 'Lombard borrowing'),
      )
    } else {
      form.append(field('Loan type', kind))
    }
    form.append(loanFields)
    readLoan = () =>
      loanFields.disabled
        ? undefined
        : {
            kind: kind.value,
            rate: +rate.value,
            frequency: frequency.value,
            capitalise: bank || capitalise.checked,
            accrued: +accrued.value,
            accruedDate: accrued.value !== '' ? accruedDate.value : '',
            repayment: +repayment.value,
            maturity: maturity.value,
          }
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
    const entry = e.applePay
      ? { ...e, applePay: { ...e.applePay, label: purchaseLabel.value.trim() } }
      : {
          name: rate ? currency.value : name.value.trim(),
          kind: payment ? kind.value : type,
          amount: +amount.value,
          currency: currency.value,
        }
    if (readLoan) entry.loan = readLoan()
    if (bank) entry.creditRate = +creditRate.value
    if (!rate && !e.applePay) entry.date = date.value
    if (account) entry.account = account.value
    if (payment) entry.repeat = repeat.value
    if (stock) {
      entry.units = +units.value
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
  if (e.applePay) purchaseLabel.focus()
  else if (!rate) name.focus()
}
