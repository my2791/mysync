import { loadSession, THEME } from './storage.js'

const dark = matchMedia('(prefers-color-scheme: dark)')

// A local copy lets every tab paint before it opens its own encrypted records.
function cached(session) {
  if (!session?.token) return
  try {
    const saved = JSON.parse(localStorage.getItem(THEME))
    if (saved?.server === session.server && saved.username === session.username &&
        ['system', 'light', 'dark'].includes(saved.choice) && Number.isSafeInteger(saved.revision)) return saved
  } catch {}
}

export function applyTheme(choice = cached(loadSession())?.choice || 'system') {
  const scheme = choice === 'system' ? (dark.matches ? 'dark' : 'light') : choice
  if (document.documentElement.dataset.theme !== scheme) {
    document.documentElement.dataset.theme = scheme
    const background = getComputedStyle(document.documentElement).getPropertyValue('--bg').trim()
    for (const meta of document.querySelectorAll('meta[name="theme-color"]')) meta.content = background
  }
  const picker = document.getElementById('theme')
  if (picker) picker.value = choice
}

export function rememberTheme(session, replica) {
  // An app that hasn't synced yet may still have an older choice.
  const revision = replica.theme_revision()
  if (loadSession()?.token !== session.token || revision <= (cached(session)?.revision || 0)) return
  const choice = replica.theme()
  const { server, username } = session
  try {
    localStorage.setItem(THEME, JSON.stringify({ server, username, choice, revision }))
  } catch {
    // A full cache shouldn't interrupt sync.
  }
  applyTheme(choice)
}

applyTheme()
dark.addEventListener('change', () => applyTheme())
addEventListener('pageshow', () => applyTheme())
addEventListener('storage', (event) => {
  if (event.key === THEME || event.key === null) applyTheme()
})
