import { h } from '../dom.js'

export function chart(base, scenario, plan, money) {
  const max = plan.years * 12
  const all = [...base.points, ...(scenario?.points || [])]
  const low = Math.min(...all),
    high = Math.max(...all)
  const range = Math.max(1, high - low)
  const floor = low < 0 ? low - range * 0.12 : Math.max(0, low - range * 0.12),
    ceil = high + range * 0.12
  const y = (n) => 180 - ((n - floor) / (ceil - floor)) * 180
  const x = (i) => (i / max) * 600
  const path = (s) => s.points.map((n, i) => (i ? 'L' : 'M') + x(i) + ',' + y(n)).join('')
  const focus = scenario || base
  const last = focus.points.length - 1
  const svg = h('.plot')
  svg.innerHTML = `<svg preserveAspectRatio="none" viewBox="0 0 600 180" aria-hidden="true">
    <defs><linearGradient id="shade" x1="0" x2="0" y1="0" y2="1"><stop stop-color="#389e81" stop-opacity=".28"/><stop offset="1" stop-color="#389e81" stop-opacity=".02"/></linearGradient></defs>
    <path d="M0 0H600M0 45H600M0 90H600M0 135H600M0 180H600" stroke="var(--line)" stroke-dasharray="4 4" fill="none"/>
    <path d="${path(focus)}L${x(last)},180H0Z" fill="url(#shade)"/>
    <path d="${path(focus)}" stroke="var(--accent)" stroke-width="3" vector-effect="non-scaling-stroke" fill="none"/>
    ${scenario ? `<path d="${path(base)}" stroke="#ce9349" stroke-width="2" stroke-dasharray="6 5" vector-effect="non-scaling-stroke" fill="none"/>` : ''}
    </svg>`
  if (focus.firstCall) {
    const month = focus.firstCall.month
    svg.append(h('.marginMarker', { style: 'left:' + x(month) / 6 + '%', title: 'First margin call · month ' + month }))
  }
  const tip = h('output.hidden')
  svg.append(h('i', { style: 'left:' + x(last) / 6 + '%;top:' + y(focus.points[last]) / 1.8 + '%' }), tip)
  svg.onpointermove = (e) => {
    const rect = svg.getBoundingClientRect()
    const i = Math.max(0, Math.min(last, Math.round(((e.clientX - rect.left) / rect.width) * max)))
    tip.className = ''
    tip.style.left = Math.max(18, Math.min(82, (i / max) * 100)) + '%'
    tip.textContent = (i ? 'Month ' + i : 'Today') + ' · ' + money(focus.points[i])
  }
  svg.onpointerleave = () => {
    tip.className = 'hidden'
  }
  const label = (n) => Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 }).format(n)
  const divisions = plan.years === 1 ? 4 : Math.min(5, plan.years)
  const tick = (i) => {
    if (!i) return 'Now'
    if (plan.years === 1) return i * 3 + ' mo'
    const now = new Date()
    const d = new Date(now.getFullYear(), now.getMonth() + Math.round((i * max) / divisions), 1)
    return plan.years % divisions ? d.toLocaleDateString('en-GB', { month: 'short', year: '2-digit' }) : d.getFullYear()
  }
  return h(
    '.chart',
    { 'aria-label': 'Projected balance from ' + money(focus.points[0]) + ' to ' + money(focus.points[last]) },
    h(
      '.scale',
      {},
      Array.from({ length: 5 }, (_, i) => h('span', {}, label(ceil - ((ceil - floor) * i) / 4))),
    ),
    svg,
    h(
      '.dates',
      {},
      Array.from({ length: divisions + 1 }, (_, i) => h('span', {}, tick(i))),
    ),
  )
}

// A layered alpine landscape, with a deterministic treeline.
export function landscape() {
  const art = h('.alps', { 'aria-hidden': true })
  const trees = Array.from({ length: 54 }, (_, i) => {
    const scale = 0.2 + ((i * 37) % 29) / 32
    const x = 250 + 5 * i
    return `<use href="#fir" transform="translate(${x},${296 - (x - 250) * 0.24}) scale(${scale})"/>`
  }).join('')
  art.innerHTML = `<svg viewBox="0 0 500 300" preserveAspectRatio="xMaxYMax slice">
  <defs>
    <linearGradient id="sky" x1="0" y1="0" x2=".6" y2="1"><stop stop-color="#f2f6ee"/><stop offset="1" stop-color="#d4e6df"/></linearGradient>
    <path id="fir" d="M0 0L-11 1 -5 -11 -10 -10 -4 -22 -7 -21 -2 -33 -4 -32 0 -46 4 -32 2 -33 7 -21 4 -22 10 -10 5 -11 11 1Z"/>
  </defs>
  <rect width="500" height="300" fill="url(#sky)"/>
  <circle cx="402" cy="85" r="40" fill="#f7c681"/>
  <path fill="#b6d1c8" d="M0 260L210 190 274 146 298 155 363 94 410 148 466 99 500 131V300H0Z"/>
  <path fill="#79a69a" d="M96 300L231 218 276 212 339 156 370 162 425 96 442 110 454 102 500 148V300Z"/>
  <path fill="#fff9e7" d="M327 128L363 94 390 126 368 114 360 124 354 115ZM392 136L425 96 442 110 454 102 482 130 452 117 444 124 429 115 424 131 418 124Z"/>
  <path fill="#558f80" d="M0 282L163 246 203 255 310 200 359 213 437 172 500 131V300H0Z"/>
  <path fill="#367567" d="M0 270Q134 240 230 279L366 230 413 225 500 172V300H0Z"/>
  <g fill="#1d594d">${trees}<path d="M0 300L0 279Q113 260 196 291T500 221V300Z"/></g>
  <g fill="#14483f"><use href="#fir" transform="translate(479 300) scale(3.3)"/><use href="#fir" transform="translate(437 300) scale(2.1)"/><use href="#fir" transform="translate(411 300) scale(1.4)"/></g></svg>`
  return art
}
