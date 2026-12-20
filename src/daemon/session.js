/**
 * Session state shared by the RPC layer, the SSE hub, and the observation loop.
 */
export class Session {
  constructor({ log } = {}) {
    this.log = log;
    this.seq = 1;
    /** @type {"idle"|"watching"|"acting"|"paused"} */
    this.status = "idle";
    this.statusLabel = null;
    this.cancelRequested = false;
    /** @type {Set<{send: (msg:any)=>void, id?: any}>} */
    this.subscribers = new Set();
    /** @type {Set<{send: (ev:any)=>void}>} */
    this.sseClients = new Set();
    this.lastFrame = null;
    this.observe = null;
  }

  nextSeq() {
    return this.seq++;
  }

  resetCancel() {
    this.cancelRequested = false;
  }

  cancel(reason = "cancel") {
    this.cancelRequested = true;
    this.emit("human.input", { kind: "cancel", reason });
  }

  setStatus(state, label = null) {
    this.status = state;
    this.statusLabel = label ?? null;
    this.emit("status", { state, label: label ?? null });
  }

  addSubscriber(conn) {
    this.subscribers.add(conn);
  }

  removeSubscriber(conn) {
    this.subscribers.delete(conn);
  }

  addSse(client) {
    this.sseClients.add(client);
  }

  removeSse(client) {
    this.sseClients.delete(client);
  }

  snapshot() {
    return {
      status: this.status,
      statusLabel: this.statusLabel,
      seq: this.seq,
      lastFrame: this.lastFrame,
      observers: this.sseClients.size,
      subscribers: this.subscribers.size,
      observing: !!this.observe?.running,
    };
  }

  emit(type, payload) {
    const ev = { type, ...payload, ts: payload?.ts ?? Date.now() };
    for (const sub of this.subscribers) {
      try {
        sub.send({ jsonrpc: "2.0", method: "event", params: ev });
      } catch {
        /* subscriber gone; socket close handler will clean up */
      }
    }
    for (const sse of this.sseClients) {
      try {
        sse.send(ev);
      } catch {
        /* ignore */
      }
    }
  }
}
