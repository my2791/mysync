import { signIn } from '../account.js'
import { signInForm } from '../account-forms.js'
import { Replica } from '../core/mysync_core.js'
import { leaveSignedOut, openStored, show, showTakenOver, startApp, statusButton } from '../shell.js'
import { saveSession, setUnsent } from '../storage.js'
import { Synced } from '../sync.js'
import { claimTab, releaseTab } from '../tab.js'
import { updateNotice } from '../update.js'
import { dashboard } from './views.js'
import { button, day } from './controls.js'

const app = 'myfinance'

function login(last, notice) {
  const form = signInForm({
    here: 'finance',
    title: 'MyFinance',
    intro: 'Sign in with your mysync account to save and sync your finances.',
    last,
    notice,
    async enter(server, username, password, code) {
      const session = await signIn(server, username, password, code)
      saveSession(session)
      await open(session)
    },
  })
  form.append(button('Explore with sample data', () => demo(last)))
  show(form)
}

async function open(session) {
  const { records, model } = await openStored(Synced, session, app, 'finance records')
  const render = dashboard(model.replica, () => model.changed(), statusButton(model), false)
  model.hasDraft = () => !!document.querySelector('dialog[open] form')
  const unsent = () => setUnsent(app, model.unsent)
  model.addEventListener('change', () => {
    render()
    unsent()
  })
  model.addEventListener('status', unsent)
  let today = day()
  model.addEventListener('synced', (e) => {
    if (today !== day() || e.detail.changed.length || e.detail.conflicts.length) {
      today = day()
      render()
    }
  })
  async function shut() {
    model.stop()
    releaseTab()
    await model.writes
    records.close()
  }
  model.addEventListener('signedout', async () => {
    await shut()
    leaveSignedOut(app, session)
  })
  claimTab(
    session,
    async () => {
      await shut()
      showTakenOver(app)
    },
    app,
  )
  document.querySelector('.sidebar').prepend(updateNotice(app, () => model.writes))
  model.start()
}

// A throwaway replica, never connected to a server or any browser storage.
function demo(last) {
  const key = btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(32))))
    .replaceAll('+', '-')
    .replaceAll('/', '_')
    .replace(/=/g, '')
  const replica = new Replica(key, '[]')
  const add = (kind, name, amount, fields = {}) =>
    replica.save_finance('', '', JSON.stringify({ kind, name, amount, currency: 'CHF', ...fields }), Date.now())
  add('Account', 'Everyday account', 18420, { date: day() })
  add('Account', 'Savings', 52000, { date: day(-1) })
  add('Rate', 'USD', 0.8, { currency: 'USD' })
  add('Investment', 'Vanguard Total World (VT)', 125, { currency: 'USD', date: day(-1), units: 1650 })
  add('Investment', 'Swiss Market ETF (CSSMI)', 138, { date: day(-1), units: 420 })
  add('Investment', 'Gold', 2500, { date: day(-1), units: 8 })
  add('Loan', 'Lombard credit line', 0, {
    date: day(),
    loan: {
      kind: 'Lombard',
      rate: 2.5,
      frequency: 'Quarterly',
      capitalise: false,
      repayment: 0,
      maturity: '',
    },
  })
  add('Purchase', 'Market Square Café', 8.5, {
    date: day(),
    applePay: { at: Date.now(), card: 'Everyday', label: 'Dining' },
  })
  add('Expense', 'Apartment rent', 2150, { repeat: 'Monthly' })
  const insurance = add('Expense', 'Health insurance', 380, { repeat: 'Monthly' })
  for (const [i, amount] of [355, 355, 360, 360, 370, 370].entries()) {
    const date = new Date()
    date.setMonth(date.getMonth() - 6 + i, 10)
    add('History', 'Premium', amount, { paymentId: insurance, date: date.toISOString().slice(0, 10) })
  }
  add('Income', 'Salary', 7200, { repeat: 'Monthly' })
  add('Expense', 'Living expenses', 470, { repeat: 'Weekly' })
  add('Expense', 'Travel', 3200, { repeat: 'Yearly' })
  add('Expense', 'New kitchen', 12400, { date: day(430), repeat: 'Once' })
  const render = dashboard(
    replica,
    () => render(),
    button('Sign in', () => login(last), 'signinButton'),
    true,
  )
}

startApp({
  app,
  open,
  signIn(last, notice) {
    if (last || notice) login(last, notice)
    else demo()
  },
})
