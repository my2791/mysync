import { h } from '../dom.js'
import { button } from './controls.js'

export const periodic = (e) => ['Expense', 'Income'].includes(e.kind) && e.repeat !== 'Once'
export const oneTime = (e) => ['Expense', 'Income'].includes(e.kind) && e.repeat === 'Once'
export const formatted = (n) => n.toLocaleString('en-CH', { minimumFractionDigits: 2, maximumFractionDigits: 2 })

export function historyPanel(row, records, amount, open) {
  const { entry, history } = row
  const money = (n) => entry.currency + ' ' + formatted(n)
  const { monthly, average, periods } = history
  const box = h(
    'section.paymentHistory',
    {},
    h(
      '.lineup',
      {},
      h('h2', {}, 'History'),
      button('＋ Add entry', () => open(), 'text'),
    ),
    h('small', {}, 'Saved plan · ' + money(monthly) + ' per month'),
  )
  if (average != null) {
    const difference = entry.amount ? (average / entry.amount - 1) * 100 : null
    box.append(
      h(
        '.historyAverage',
        {},
        h('small', {}, 'Historical average · ' + entry.repeat.toLowerCase()),
        h('strong', {}, money(average)),
        difference != null && h('span', {}, (difference > 0 ? '+' : '') + difference.toFixed(1) + '% vs plan'),
      ),
      button(
        'Use historical average',
        () => {
          amount.value = average
          amount.focus()
        },
        'text',
      ),
    )
  }
  box.append(
    h(
      'small',
      {},
      'Only completed periods with entries count towards the average. Record 0 for a period with no spending or income.',
    ),
  )
  const recent = periods.slice(0, 6)
  const max = Math.max(entry.amount, ...recent.map((p) => p.amount), 0.01)
  for (const period of recent) {
    box.append(
      h(
        '.historyBar',
        {},
        h(
          'span',
          {},
          period.start.slice(0, entry.repeat === 'Yearly' ? 4 : entry.repeat === 'Weekly' ? 10 : 7),
          period.complete ? '' : ' *',
        ),
        h(
          'span.track',
          {},
          h('i', { style: 'width:' + (100 * period.amount) / max + '%' }),
          h('b', { style: 'left:' + (100 * entry.amount) / max + '%' }),
        ),
        formatted(period.amount),
      ),
    )
  }
  if (recent.length) box.append(h('small', {}, 'Marker = plan · * current period'))
  const entries = records
    .filter((r) => r.entry.paymentId === row.id)
    .sort((a, b) => b.entry.date.localeCompare(a.entry.date))
  for (const item of entries) {
    const e = item.entry
    box.append(
      button(
        [
          h(
            'span',
            {},
            e.name || 'Manual entry',
            h('small', {}, e.date + ' · ' + (e.applePay ? 'Apple Pay' : 'Manual')),
          ),
          h('strong', {}, money(e.amount)),
        ],
        () => open(item),
        'historyRow',
      ),
    )
  }
  return box
}
