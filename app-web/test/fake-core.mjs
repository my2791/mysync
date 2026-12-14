export class Replica {
  ops = []
  drain_persist() {
    const ops = this.ops
    this.ops = []
    return JSON.stringify(ops)
  }
  unsent() { return 0 }
}

export class Session {
  sync_request() { return JSON.stringify({ url: 'https://example.org/sync' }) }
  finish_sync() { return JSON.stringify({ more: this.more }) }
}

export const sync_status = (_unsent, _syncing, _fetching, _offline, problem) => JSON.stringify({ text: problem })
export const server_url = url => url
export const request_refused = () => ''
