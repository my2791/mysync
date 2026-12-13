import { bufferLimit } from './files.js'
import { h } from '../dom.js'

// Keep a live PDF's scroll position through sync, and never display a late
// download in the pane for another document.
export function previewPane(library, pane) {
  let version, url, request
  function clear() {
    request?.abort()
    if (url) URL.revokeObjectURL(url)
    version = url = request = undefined
    pane.replaceChildren()
  }
  async function display(item) {
    if (!item) return clear()
    const data = item.data
    const text = /^(text\/|application\/json)/.test(data.mime) || /\.(txt|md|csv|json|log|ini)$/i.test(item.name)
    const image = /^image\/(jpeg|png|gif|webp|avif)$/.test(data.mime)
    const pdf = data.mime === 'application/pdf' || (!data.mime && /\.pdf$/i.test(item.name))
    const next = JSON.stringify([item.id, data.key, image, pdf, text])
    if (version === next) return
    clear()
    version = next
    const hint = message => pane.replaceChildren(h('p.hint', {}, message))
    if (data.size > bufferLimit || (!image && !pdf && !text)) return hint('Download this file to open it in another app.')
    if (text && data.size > 2 * 1024 * 1024) return hint('Text preview is limited to 2 MiB. Download to read the full file.')
    const controller = request = new AbortController()
    const { signal } = controller
    hint('Opening file…')
    try {
      const blob = await library.read(data, signal)
      if (signal.aborted) return
      if (text && !image && !pdf) {
        const content = await blob.text()
        if (!signal.aborted) pane.replaceChildren(h('pre', {}, content))
        return
      }
      if (pdf) return await renderPdf(blob, pane, signal)
      url = URL.createObjectURL(blob)
      pane.replaceChildren(h('img', { src: url, alt: item.name, onerror: () => { if (!signal.aborted) hint('Unable to display this image.') } }))
    } catch (error) {
      if (signal.aborted) return
      hint('Could not open the preview. ' + error.message)
      pane.append(h('button', { type: 'button', onclick: () => { clear(); display(item) } }, 'Try again'))
    }
  }
  return { display, clear }
}

// Render one page at a time. The worker receives local bytes, never a document URL.
async function renderPdf(blob, pane, signal) {
  const pdf = await import(new URL(PDF_MODULE, import.meta.url).href)
  pdf.GlobalWorkerOptions.workerSrc = new URL(PDF_WORKER, import.meta.url).href
  const data = await blob.arrayBuffer()
  if (signal.aborted) return
  const task = pdf.getDocument({ data, useWasm: false, useSystemFonts: true })
  signal.addEventListener('abort', () => task.destroy(), { once: true })
  const doc = await task.promise
  if (signal.aborted) return
  let number = 1
  const label = h('span', { 'aria-live': 'polite' })
  const previous = h('button', { type: 'button', onclick: () => draw(-1) }, 'Previous')
  const next = h('button', { type: 'button', onclick: () => draw(1) }, 'Next')
  const page = h('div.paper')
  pane.replaceChildren(h('div.pages', {}, previous, label, next), page)
  async function draw(step) {
    number += step
    previous.disabled = next.disabled = true
    label.textContent = number + ' / ' + doc.numPages
    try {
      const source = await doc.getPage(number)
      if (signal.aborted) return
      const { width, height } = source.getViewport({ scale: 1 })
      const viewport = source.getViewport({ scale: Math.min(1800 / width, 3000 / height) })
      const canvas = h('canvas', { width: Math.ceil(viewport.width), height: Math.ceil(viewport.height),
        'aria-label': 'PDF page ' + number })
      await source.render({ canvas, viewport }).promise
      if (!signal.aborted) {
        page.replaceChildren(canvas)
        page.scrollTop = 0
      }
      source.cleanup()
    } catch (error) {
      if (!signal.aborted) page.replaceChildren(h('p.hint', {}, 'Cannot render this page. ' + error.message))
    } finally {
      previous.disabled = number === 1
      next.disabled = number === doc.numPages
    }
  }
  await draw(0)
}
