import { h } from '../dom.js'
import { accountSetting, appMenu } from '../menu.js'
import { FINANCE_CURRENCY } from '../storage.js'
import { borrowing, debtSummary, loanResult } from './loans.js'
import { periodic, oneTime, formatted } from './history.js'
import { edit } from './editor.js'
import { chart, landscape } from './art.js'

import { button, currencies, day, dialog, select } from './controls.js'

const payment = (e) => periodic(e) || oneTime(e)
const editorType = (e) => (oneTime(e) ? 'Event' : periodic(e) ? 'Payment' : e.kind)
const purchaseDetails = ({ applePay }) => ['Apple Pay', applePay.label, applePay.card].filter(Boolean).join(' · ')
const tabs = ['Overview', 'Accounts', 'Investments', 'Loans', 'Payments', 'Simulations']
const icons = {
  Accounts: 'M2 9l10-6 10 6H2 M5 12v6m5-6v6m4-6v6m5-6v6M2 21h20',
  Investments: 'M2 18l7-8 5 4 8-10m-7 0h7v7',
  Loans: 'M3 5h18v14H3zM3 10h18M7 15h4',
  Purchases: 'M2 5h20v14H2zM2 10h20M6 15h4',
  Payments: 'M3 8h18l-5-5m5 13H3l5 5',
  Simulations: 'M8 3h8m-6 0v7L4 19q-1 2 2 2h12q3 0 2-2l-6-9V3M8 14h8',
  Income: 'M19 5L5 19M5 7v12h12',
  Expense: 'M5 19L19 5M7 5h12v12',
  Rate: 'M2 8h18l-4-4m6 12H4l4 4',
}
function icon(name) {
  const wrap = h('span.glyph', { 'aria-hidden': true })
  wrap.innerHTML =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="' +
    icons[name] +
    '"/></svg>'
  return wrap
}
const fmt = (n, digits = 0) =>
  n.toLocaleString('en-CH', { minimumFractionDigits: digits, maximumFractionDigits: digits })
const pretty = (date) =>
  new Date(date + 'T12:00').toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: 'numeric' })
const defaults = () => ({
  basis: 'Planned',
  years: 5,
  growth: 5,
  inflation: 2,
  spending: 100,
  funding: '',
  draw: 0,
  capitalise: null,
  shock: 0,
  shockMonth: 1,
  loanRates: {},
  excluded: [],
})
const palette = ['#176555', '#64a594', '#f0b463', '#9399c8', '#ce8166', '#8da4b2']

export function dashboard(replica, changed, status, demo) {
  let tab = 'Overview'
  const plan = { ...defaults(), currency: localStorage.getItem(FINANCE_CURRENCY) || 'CHF' }
  const root = h('div.shell', { 'data-open': 'note' })
  const main = h('div.workspace.finance')
  const nav = h('ul.notes.filters')
  const shortcuts = h('ul.notes.shortcuts')
  const section = h('h2.section')
  const title = h('strong.heading-text', { tabindex: -1 })
  const action = h('button.primary', { type: 'button' })
  const money = (n, d) => plan.currency + ' ' + fmt(n, d)
  const report = () => JSON.parse(replica.finance_report(JSON.stringify({ ...plan, today: day() })))
  const go = (name) => {
    tab = name
    render()
    root.dataset.open = 'note'
    main.scrollTop = 0
    title.focus({ preventScroll: true })
  }
  function editor(type, row) {
    edit(replica, changed, plan.currency, type, row, () => records)
  }
  function add() {
    const popup = dialog('Add to MyFinance')
    for (const type of ['Account', 'Investment', 'Loan', 'Payment', 'Rate']) {
      popup.append(
        button(
          [icon(type === 'Rate' ? type : type + 's'), type === 'Rate' ? 'Exchange rate' : type],
          () => {
            popup.close()
            editor(type)
          },
          'choice',
        ),
      )
    }
  }
  const currency = select(currencies, plan.currency, 'Reporting currency', changeCurrency)
  function changeCurrency(value) {
    currency.value = value
    plan.currency = value
    localStorage.setItem(FINANCE_CURRENCY, value)
    render()
  }
  function settings() {
    const popup = h('dialog.settings', { 'aria-label': 'Settings' })
    popup.append(
      h(
        'header.bar',
        {},
        h('strong', {}, 'Settings'),
        h('span.spacer'),
        button('Close', () => popup.close()),
      ),
      h(
        'div.body',
        {},
        h('strong', {}, 'Reporting currency'),
        h(
          'p.hint',
          {},
          'Choose the currency for totals and projections on this device. Manage exchange rates in Accounts.',
        ),
        select(currencies, plan.currency, 'Reporting currency', changeCurrency),
        h('hr'),
        accountSetting(),
      ),
    )
    popup.onclose = () => popup.remove()
    root.append(popup)
    popup.showModal()
  }

  const search = h('input', {
    type: 'search',
    placeholder: 'Search',
    'aria-label': 'Search finance records',
    autocomplete: 'off',
    oninput: () => showShortcuts(),
  })
  const back = button(
    '‹ Finance',
    () => {
      root.dataset.open = 'list'
      nav.querySelector('[aria-current]')?.focus()
    },
    'back',
  )
  root.append(
    h(
      'aside.sidebar',
      {},
      h('header.bar', {}, search),
      h(
        'div.lists',
        {},
        h('nav', { 'aria-label': 'Finance' }, nav),
        section,
        shortcuts,
        h(
          'div.add',
          {},
          button('Add account', () => editor('Account')),
        ),
      ),
      appMenu('finance'),
      h('footer.bar', {}, status, h('span.spacer'), button('Settings', settings, 'link')),
    ),
    h(
      'main.pane',
      {},
      h('header.bar', {}, back, title, h('span.spacer'), h('span.updated', {}, pretty(day())), currency, action),
      demo && h('div.demo', {}, 'Sample data · Changes are temporary'),
      main,
    ),
  )
  document.getElementById('app').replaceChildren(root)

  let records = []
  function showShortcuts() {
    const query = search.value.trim().toLowerCase()
    section.textContent = query ? 'Search results' : 'Accounts'
    const matches = records.filter(({ entry: e }) =>
      query
        ? [e.name, e.kind, e.symbol, e.currency, e.applePay ? purchaseDetails(e) : ''].some((field) =>
            field.toLowerCase().includes(query),
          )
        : e.kind === 'Account',
    )
    shortcuts.replaceChildren(
      ...matches.map((row) => {
        const e = row.entry
        const detail = e.applePay ? purchaseDetails(e) : payment(e) ? e.kind + ' · ' + e.repeat : e.symbol || e.kind
        return h(
          'li',
          {},
          h(
            'button',
            {
              type: 'button',
              'aria-label': 'Edit ' + e.name,
              onclick: () => editor(editorType(e), row),
            },
            h('span.title', {}, e.name),
            h(
              'span.meta',
              {},
              query ? detail + ' · ' : '',
              e.kind === 'Rate' ? 'CHF ' + e.amount : e.currency + ' ' + fmt(e.amount * (e.units || 1), 2),
            ),
          ),
        )
      }),
    )
    if (query && !matches.length) shortcuts.append(h('li.none', {}, 'No matching records'))
  }

  function line(row) {
    const { entry: e, history, conflict } = row
    const detail = e.applePay
      ? purchaseDetails(e)
      : payment(e)
        ? oneTime(e)
          ? e.kind + ' · ' + pretty(e.date) + (e.date < day() ? ' · Past' : '')
          : e.repeat + ' · ' + e.currency + ' ' + formatted(history.monthly) + ' / month'
        : e.kind === 'Investment'
          ? [e.symbol, e.units + ' × ' + e.currency + ' ' + e.amount].filter(Boolean).join(' · ')
          : e.kind === 'Rate'
            ? 'CHF per ' + e.currency
            : e.loan
              ? e.loan.kind + ' · ' + e.loan.rate + '% · ' + e.loan.frequency.toLowerCase()
              : 'Cash balance'
    const accountDebt = tab === 'Loans' && e.kind === 'Account'
    const amount =
      e.kind === 'Rate'
        ? 'CHF ' + e.amount
        : (e.applePay || e.kind === 'Expense' || e.kind === 'Loan' || accountDebt
            ? '− '
            : e.kind === 'Income'
              ? '+ '
              : '') +
          e.currency +
          ' ' +
          fmt(accountDebt ? Math.max(0, -e.amount) : e.amount * (e.units || 1), 2)
    return button(
      [
        h('span.tile', { 'data-kind': e.kind }, icon(payment(e) || e.kind === 'Rate' ? e.kind : e.kind + 's')),
        h(
          'span.desc',
          {},
          h('strong', {}, conflict ? 'Conflict copy · ' : '', e.name),
          h('small', {}, detail),
          history &&
            h(
              'small',
              {},
              history.average == null
                ? 'No completed history'
                : e.repeat + ' average · ' + e.currency + ' ' + formatted(history.average),
            ),
          e.paymentId && h('small', {}, records.find((r) => r.id === e.paymentId)?.entry.name || 'Missing payment'),
          e.account && h('small', {}, records.find((r) => r.id === e.account)?.entry.name || 'Missing account'),
          e.applePay &&
            h(
              'small',
              {},
              new Date(e.applePay.at).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }),
            ),
          !e.applePay &&
            !payment(e) &&
            e.kind !== 'Rate' &&
            h('small', {}, e.date ? 'As of ' + pretty(e.date) : 'Date not recorded'),
          e.loan?.accruedDate &&
            h(
              'small',
              {},
              'Accrued interest · ' +
                e.currency +
                ' ' +
                fmt(e.loan.accrued, 2) +
                ' as of ' +
                pretty(e.loan.accruedDate),
            ),
        ),
        h('strong.amount', { 'data-kind': e.kind }, amount),
        h('span.arrow', {}, '›'),
      ],
      () => editor(editorType(e), row),
      'record',
    )
  }
  function list(rows, type) {
    return rows.length
      ? rows.map(line)
      : h(
          '.no-records',
          {},
          'No ' + type.toLowerCase() + 's yet. ',
          button('Add ' + type.toLowerCase(), () => editor(type), 'text'),
        )
  }
  const heading = (name, action) => h('.lineup', {}, h('h2', {}, name), action)
  function allocation(rows, total) {
    const assets = rows
      .filter((r) => ['Investment', 'Account'].includes(r.entry.kind) && r.value > 0)
      .sort((a, b) => b.value - a.value)
    const slices = assets.slice(0, 5)
    if (assets.length > 5)
      slices.push({ entry: { name: 'Other assets' }, value: assets.slice(5).reduce((a, b) => a + b.value, 0) })
    let at = 0
    const stops = slices.map(({ value }, i) => {
      const start = at
      at += (value / total) * 100
      return palette[i] + ' ' + start + '% ' + at + '%'
    })
    const ring = h(
      '.ring',
      {},
      h('div', {}, h('strong', {}, assets.length), h('small', {}, assets.length === 1 ? 'Asset' : 'Assets')),
    )
    if (stops.length) ring.style.background = 'conic-gradient(' + stops.join(',') + ')'
    return h(
      'section.card.allocation',
      {},
      h('h2', {}, 'Asset allocation'),
      ring,
      slices.map(({ entry, value }, i) =>
        h(
          '.slice',
          {},
          h('i', { style: 'background:' + palette[i] }),
          h('span', {}, entry.name),
          h('b', {}, fmt((value / total) * 100, 1) + '%'),
        ),
      ),
      !total && h('small', {}, 'Add an account or investment to see the split.'),
    )
  }
  function overview(rows, t, payments) {
    const net = t.cash + t.stocks - t.debt
    const flow = t.income - t.expenses
    return h(
      '.panels',
      {},
      h(
        'section.card.worth',
        {},
        heading(
          'Net worth',
          h(
            '.periods',
            {},
            [...new Set([1, 5, 10, 20, plan.years])]
              .sort((a, b) => a - b)
              .map((n) =>
                button(
                  n + 'Y',
                  () => {
                    plan.years = n
                    plan.shockMonth = Math.min(plan.shockMonth, n * 12)
                    render()
                  },
                  plan.years === n ? 'active' : '',
                ),
              ),
          ),
        ),
        h('.big', {}, h('span', {}, plan.currency + ' '), fmt(net, 2)),
        h(
          '.flow',
          {},
          h('b', { 'data-negative': flow < 0 }, (flow >= 0 ? '+' : '−') + money(Math.abs(flow), 2)),
          'planned monthly cash flow',
        ),
        debtSummary(rows, t, money),
        chart(t.baseline, null, plan, money),
        h(
          '.caption',
          {},
          t.baseline.shortfall
            ? 'First uncovered expense in month ' + t.baseline.shortfall
            : 'Projected net worth · ' + plan.growth + '% return, ' + plan.inflation + '% inflation',
        ),
      ),
      allocation(rows, t.cash + t.stocks),
      h(
        'section.card.upcoming',
        {},
        heading(
          'Periodic payments',
          button('View all →', () => go('Payments'), 'text'),
        ),
        list(payments.slice(0, 4), 'Payment'),
      ),
      h(
        'section.card.explore',
        {},
        landscape(),
        h(
          'div',
          {},
          h('small', {}, icon('Simulations'), ' SIMULATIONS'),
          h('h2', {}, 'What if things change?'),
          h('p', {}, 'Adjust your income, expenses and returns to see how long your money could last.'),
          button('Run a simulation  →', () => go('Simulations'), 'primary'),
        ),
      ),
    )
  }

  function simulations(rows, t) {
    const results = h('section.card.forecast')
    const loans = rows.filter((r) => r.entry.loan)
    const refresh = () => {
      const { totals: t, eventIssues } = report()
      if (t && !eventIssues.length) update(t)
      else render()
    }
    const funding = h('div', {}, borrowing(rows, plan, refresh))
    function update(data) {
      const { baseline, scenario } = data
      const end = (s) => (s.shortfall ? 'Shortfall in month ' + s.shortfall : money(s.points.at(-1)))
      results.replaceChildren(
        h('h2', {}, 'Projected net worth'),
        h('.big', {}, end(scenario)),
        h(
          'small',
          {},
          scenario.shortfall
            ? 'First month with an uncovered cost'
            : 'After ' + plan.years + ' years with your changes',
        ),
        chart(baseline, scenario, plan, money),
        h('.lineup.keys', {}, h('b', {}, 'Simulation'), h('span', {}, 'Current plan · ' + end(baseline))),
        loans.some((r) => !plan.excluded.includes(r.id)) && loanResult(scenario, money, loans),
        h(
          'p.hint',
          {},
          'Both plans use the same constant annual return and inflation. Income stays flat. Recurring expenses rise with inflation. Income pays down the selected account’s borrowing before earning credit interest. Expenses can take it below zero if borrowing is enabled. Market drops and rate changes apply only to the simulation. One-time expenses stay fixed.',
        ),
        h(
          'p.hint',
          {},
          'Illustrative nominal amounts. No other market volatility, taxes, fees or exchange-rate changes are modeled.',
        ),
      )
    }
    update(t)
    const inputs = h(
      'section.card.inputs',
      {},
      heading(
        'Assumptions',
        button(
          'Reset',
          () => {
            Object.assign(plan, defaults())
            render()
          },
          'text',
        ),
      ),
    )
    const bases = { Planned: 'Planned amounts', Average: 'Historical averages', Last12: 'Last 12 months' }
    inputs.append(
      h(
        'label.basis',
        {},
        'Payment amounts',
        h(
          'select',
          {
            onchange: (e) => {
              plan.basis = e.target.value
              render()
            },
          },
          Object.entries(bases).map(([id, title]) => h('option', { value: id, selected: plan.basis === id }, title)),
        ),
      ),
    )
    if (plan.basis !== 'Planned') {
      const fallback = rows.filter(
        (r) => r.history && r.history[plan.basis === 'Average' ? 'average' : 'last12'] == null,
      )
      inputs.append(
        h(
          'p.hint',
          {},
          plan.basis === 'Last12'
            ? 'Previous 12 full calendar months. Incomplete coverage uses the plan.'
            : 'Only completed periods with entries count.',
          fallback.length ? ' Using plan for ' + fallback.map((r) => r.entry.name).join(', ') + '.' : '',
        ),
      )
    }
    if (loans.length) inputs.append(funding)
    for (const { id, entry } of loans) {
      const rate = h('input', {
        type: 'number',
        step: 'any',
        min: 0,
        max: 100,
        inputmode: 'decimal',
        placeholder: String(entry.loan.rate),
        value: plan.loanRates[id] ?? '',
        oninput: () => {
          if (!rate.validity.valid || rate.value === '') delete plan.loanRates[id]
          else plan.loanRates[id] = +rate.value
          error.textContent = rate.validity.valid ? '' : 'Use 0–100%. Using the saved rate.'
          refresh()
        },
      })
      const error = h('small.alert', { role: 'status' })
      inputs.append(h('label.simRate', {}, entry.name + ' · simulated annual rate (%)', rate), error)
    }
    let timing
    for (const [key, title, min, max, step] of [
      ['years', 'Years', 1, 60, 1],
      ['growth', 'Annual return', -10, 20, 0.5],
      ['inflation', 'Inflation', 0, 15, 0.5],
      ['spending', 'Recurring spending', 0, 200, 5],
      ['shock', 'Market drop', 0, 100, 5],
      ['shockMonth', 'Month of drop', 1, plan.years * 12, 1],
    ]) {
      const output = h('span.sliderValue')
      const unit = key === 'years' || key === 'shockMonth' ? '' : '%'
      const slider = h('input', {
        type: 'range',
        'aria-label': title,
        min,
        max,
        step,
        value: plan[key],
        oninput: () => {
          plan[key] = +slider.value
          output.textContent = plan[key] + unit
          if (key === 'years' || key === 'shock') timing()
          refresh()
        },
      })
      const label = h('label.slider', {}, title, output, slider)
      output.textContent = plan[key] + unit
      if (key === 'shockMonth') {
        timing = () => {
          label.hidden = !plan.shock
          slider.max = plan.years * 12
          plan.shockMonth = +slider.value
          output.textContent = slider.value
        }
        timing()
      }
      inputs.append(label)
    }
    inputs.append(
      h('h2', {}, 'Included in simulation'),
      h(
        'p.hint',
        {},
        'Accounts include their own borrowing. Payments on excluded accounts use shared cash unless you also uncheck the payment.',
      ),
    )
    for (const kind of ['Income', 'Expense', 'Account', 'Investment', 'Loan']) {
      const group = rows.filter((r) => r.entry.kind === kind && !oneTime(r.entry))
      if (!group.length) continue
      inputs.append(h('h3', {}, kind))
      for (const { id, entry: e, history } of group)
        inputs.append(
          h(
            'label.check',
            {},
            h('input', {
              type: 'checkbox',
              checked: !plan.excluded.includes(id),
              onchange: (event) => {
                plan.excluded = event.target.checked ? plan.excluded.filter((x) => x !== id) : [...plan.excluded, id]
                if (e.loan) funding.replaceChildren(borrowing(rows, plan, refresh))
                refresh()
              },
            }),
            e.name,
            h(
              'small',
              {},
              e.currency + ' ' + (history ? formatted(history.simulated) + ' / month' : fmt(e.amount * (e.units || 1))),
            ),
          ),
        )
    }
    return h('.simulation', {}, inputs, results)
  }

  function events(rows) {
    const items = rows.filter((r) => oneTime(r.entry)).sort((a, b) => a.entry.date.localeCompare(b.entry.date))
    return h(
      'section.card.ledger',
      {},
      heading(
        'One-time events',
        button('＋ Add event', () => editor('Event'), 'text'),
      ),
      h(
        'p.hint',
        {},
        'Only included in the simulation. Past events and events outside the selected years have no effect.',
      ),
      items.map((row) =>
        h(
          '.eventRow',
          {},
          h('input', {
            type: 'checkbox',
            'aria-label': 'Include ' + row.entry.name,
            checked: !plan.excluded.includes(row.id),
            disabled: row.entry.date < day(),
            onchange: (e) => {
              plan.excluded = e.target.checked ? plan.excluded.filter((x) => x !== row.id) : [...plan.excluded, row.id]
              render()
            },
          }),
          line(row),
        ),
      ),
    )
  }

  function render() {
    const { rows, issues, eventIssues, totals: t } = report()
    if (tab === 'Simulations') issues.push(...eventIssues)
    rows.sort((a, b) => a.entry.name.localeCompare(b.entry.name))
    const purchases = rows.filter((r) => r.entry.applePay).sort((a, b) => b.entry.applePay.at - a.entry.applePay.at)
    const payments = rows.filter((r) => periodic(r.entry))
    const rates = rows.filter((r) => r.entry.kind === 'Rate')
    records = rows
    showShortcuts()
    const counts = {
      Accounts: rows.filter((r) => r.entry.kind === 'Account').length,
      Loans: rows.filter((r) => r.entry.loan).length,
      Investments: rows.filter((r) => r.entry.kind === 'Investment').length,
      Payments: payments.length + purchases.length,
    }
    nav.replaceChildren(
      ...tabs.map((name) =>
        h(
          'li',
          { class: tab === name ? 'selected' : '' },
          h(
            'button',
            { type: 'button', 'aria-current': tab === name && 'page', onclick: () => go(name) },
            h(
              'span.title',
              {},
              name,
              counts[name] != null && h('span.count', { 'aria-hidden': 'true' }, String(counts[name])),
            ),
          ),
        ),
      ),
    )
    const type = tab.slice(0, -1)
    const specific = ['Accounts', 'Investments', 'Loans', 'Payments'].includes(tab)
    title.textContent = tab
    action.replaceChildren('＋ Add', specific ? h('span.action-type', {}, ' ' + type.toLowerCase()) : '')
    action.setAttribute('aria-label', specific ? '＋ Add ' + type.toLowerCase() : '＋ Add')
    action.onclick = specific ? () => editor(type) : add
    main.replaceChildren()
    if (issues.length)
      main.append(
        h(
          'section.card.warning',
          {},
          issues.join(' '),
          button('Manage rates', () => go('Accounts'), 'text'),
        ),
      )
    if (tab === 'Overview' && t) main.append(overview(rows, t, payments))
    else if (tab === 'Simulations') {
      main.append(events(rows))
      if (t && !eventIssues.length) main.append(simulations(rows, t))
    } else if (specific) {
      const here =
        tab === 'Payments' ? payments : rows.filter((r) => (type === 'Loan' ? r.entry.loan : r.entry.kind === type))
      const sub =
        tab === 'Loans'
          ? 'Outstanding debt'
          : tab === 'Payments'
            ? 'Planned monthly cash flow'
            : tab === 'Accounts'
              ? 'Net liquidity'
              : 'Market value'
      main.append(
        h(
          'section.card.ledger',
          {},
          heading(
            sub,
            t &&
              h(
                'strong',
                {},
                money(
                  tab === 'Loans'
                    ? t.debt
                    : tab === 'Payments'
                      ? t.income - t.expenses
                      : tab === 'Accounts'
                        ? t.liquidity
                        : t.stocks,
                  2,
                ),
              ),
          ),
          h(
            'p.hint',
            {},
            tab === 'Loans'
              ? 'Includes borrowing on cash accounts. Only add loans that are separate from those balances.'
              : tab === 'Payments'
                ? 'Open a payment to record history and compare it with your plan. Set one-time events in Simulations.'
                : tab === 'Accounts'
                  ? 'Enter cash as shown by your bank. A negative balance also appears in Loans and counts once.'
                  : 'Prices are snapshots. Open a holding to update its price.',
          ),
          list(here, type),
          tab === 'Loans' && t && debtSummary(rows, t, money),
          tab === 'Loans' &&
            t &&
            here.length > 0 &&
            h('p.hint', {}, 'Next month’s scheduled loan payments · ' + money(t.baseline.service, 2)),
          tab === 'Loans' && button('Run a simulation →', () => go('Simulations'), 'text'),
        ),
      )
      if (tab === 'Payments')
        main.append(
          h(
            'section.card.ledger',
            {},
            heading('Apple Pay purchases', String(purchases.length)),
            h(
              'p.hint',
              {},
              purchases.length
                ? 'Open a purchase to assign it to an expense or change its label.'
                : 'Add Log Apple Pay Purchase to a Transaction automation in Shortcuts on your iPhone.',
            ),
            purchases.map(line),
          ),
        )
      if (tab === 'Accounts')
        main.append(
          h(
            'section.card.ledger',
            {},
            heading(
              'Exchange rates',
              button('＋ Add rate', () => editor('Rate'), 'text'),
            ),
            h('p.hint', {}, 'Rates are in Swiss francs per unit. Change the display currency in the top bar.'),
            rates.map(line),
          ),
        )
    }
  }
  render()
  return render
}
