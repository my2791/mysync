// Carries requests to the server, which lives elsewhere than this app. What
// to ask and what the answers mean is the core's business (client.rs).

import { request_refused, server_url } from './core/mysync_core.js'

export class ApiError extends Error {
  /** `failure` is the core's account of what went wrong. */
  constructor(failure) {
    super(failure.message)
    this.status = failure.status
    /** The server could not be reached; nothing is wrong. */
    this.unreachable = failure.unreachable
    this.data = { code_required: failure.code_required, wrong_code: failure.wrong_code }
  }
}

/** Tidies what was typed as the server's address: `sync.example.org` works. */
export const serverUrl = (text) => server_url(text)

/** Sends a request the core wrote, and gives back the answer for the core to read. */
export async function send(requestJson) {
  const request = JSON.parse(requestJson)
  // Nothing goes to an address it would reach unencrypted (http://). The core
  // wrote the answer for that, and reads from it why nothing was sent.
  const refused = request_refused(request.url)
  if (refused) return refused
  const headers = {}
  if (request.body != null) headers['content-type'] = 'application/json'
  if (request.token) headers.authorization = `Bearer ${request.token}`
  try {
    const response = await fetch(request.url, { method: request.method, headers, body: request.body ?? undefined, cache: 'no-store' })
    return JSON.stringify({ status: response.status, body: await response.text() })
  } catch {
    return JSON.stringify({ status: 0, body: '' })
  }
}

/** Whether something with a session in it may be sent to this address: the core's rule, as in `send`. */
export const encrypted = (url) => !request_refused(url)

/** Runs a call into the core; a failure it reports becomes an ApiError. */
export function core(call) {
  try {
    return call()
  } catch (error) {
    let failure
    try {
      failure = JSON.parse(error.message).failure
    } catch {}
    throw failure ? new ApiError(failure) : error
  }
}
