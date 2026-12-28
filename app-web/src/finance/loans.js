import { h } from '../dom.js'
import { select } from './controls.js'

const lombard = (row) => row.entry.loan?.kind === 'Lombard'
const percent = (n) => (n == null ? '—' : n.toFixed(1) + '%')
const metric = (label, value) => h('div', {}, h('small', {}, label), h('strong', {}, value))

export function debtSummary(rows, totals, money) {
  const loans = rows.filter((row) => row.entry.loan)
  if (!loans.length) return null
  return h(
    '.loanSummary',
    {},
    h(
      '.loanMetrics',
      {},
      metric('Gross assets', money(totals.cash + totals.stocks, 2)),
      metric('Outstanding debt', money(totals.debt, 2)),
      loans.some(lombard) && metric('Available credit', money(totals.available, 2)),
    ),
    loans
      .filter(lombard)
      .map(({ entry, security: s }) =>
        h(
          '.creditLine',
          {},
          h(
            '.lineup',
            {},
            h('strong', {}, entry.name),
            h('span', {}, percent(s.ltv) + ' LTV · ' + entry.loan.maxLtv + '% max'),
          ),
          h('progress', { max: entry.loan.maxLtv, value: s.ltv || 0, 'aria-label': entry.name + ' LTV' }),
          h('small', {}, money(s.collateral, 2) + ' pledged · ' + money(s.available, 2) + ' available'),
          s.call && h('b.alert', {}, 'Margin call · above the maximum LTV'),
          s.overLimit && h('b.alert', {}, 'Above the credit limit'),
        ),
      ),
  )
}

export function borrowing(rows, plan, update) {
  const choices = rows.filter((row) => lombard(row) && !plan.excluded.includes(row.id))
  if (!choices.some((row) => row.id === plan.funding)) {
    Object.assign(plan, { funding: '', draw: 0, capitalise: null })
  }
  const controls = h('.borrowing')
  if (!choices.length) return controls
  const options = h('div')
  const choose = h(
    'select',
    { 'aria-label': 'Fund living costs' },
    h('option', { value: '' }, 'Use cash and investments'),
    choices.map(({ id, entry }) => h('option', { value: id, selected: id === plan.funding }, entry.name)),
  )
  function details() {
    options.replaceChildren()
    const loan = choices.find((row) => row.id === plan.funding)?.entry
    if (!loan) return
    const error = h('small.alert', { role: 'status' })
    const draw = h('input', {
      type: 'number',
      min: 0,
      max: 1e15,
      step: 'any',
      inputmode: 'decimal',
      value: plan.draw || '',
      placeholder: 'Cover cash shortfalls',
      oninput: () => {
        error.textContent = draw.validity.valid ? '' : 'Check the draw amount. Using the last valid amount.'
        if (!draw.validity.valid) return
        plan.draw = +draw.value
        update()
      },
    })
    const modes = ['Pay from cash', 'Capitalise interest']
    options.append(
      h('label', {}, 'Monthly draw (' + loan.currency + ')', draw),
      error,
      h('small', {}, 'Leave blank or enter 0 to borrow only after cash runs out. Fixed draws start in month one.'),
      h(
        'label',
        {},
        'Interest when due',
        select(modes, modes[Number(plan.capitalise ?? loan.loan.capitalise)], 'Interest when due', (mode) => {
          plan.capitalise = mode === modes[1]
          update()
        }),
      ),
    )
  }
  choose.onchange = () => {
    Object.assign(plan, { funding: choose.value, draw: 0, capitalise: null })
    details()
    update()
  }
  details()
  controls.append(h('label', {}, 'Fund living costs', choose), options)
  return controls
}

export function loanResult(p, money) {
  const call = p.firstCall
  return h(
    '.loanSummary',
    {},
    h(
      '.loanMetrics',
      {},
      metric('Debt at end', money(p.debt, 2)),
      metric('Total drawn', money(p.drawn, 2)),
      metric('Available credit', money(p.available, 2)),
      metric('New interest', money(p.interest, 2)),
      metric('Capitalised', money(p.capitalised, 2)),
      p.ltv != null && metric('Selected loan LTV', percent(p.ltv)),
    ),
    p.limited && h('p.alert', {}, 'Draw limited in month ' + p.limited + '. Remaining costs use cash and investments.'),
    call
      ? h(
          '.callout',
          {},
          h('strong', {}, 'First margin call · month ' + call.month + ' · ' + call.name),
          h(
            'p',
            {},
            (call.ltv == null ? 'No collateral' : percent(call.ltv) + ' LTV') +
              ' · ' +
              money(call.repayment, 2) +
              ' required in cash',
          ),
          h(
            'p',
            {},
            p.calls +
              (p.calls === 1 ? ' margin call · ' : ' margin calls · ') +
              money(p.forcedSales, 2) +
              ' of forced sales in total',
          ),
        )
      : h('strong', {}, 'No margin calls projected'),
    h(
      'p.hint',
      {},
      'Draws stop at the credit or LTV limit. Interest above the credit limit is paid in cash. A margin call uses available cash first, then sells unpledged and finally pledged holdings to restore the limit.',
    ),
  )
}
