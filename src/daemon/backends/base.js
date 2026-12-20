/**
 * Backend interface. A backend turns the canonical Computer Use API into real
 * desktop operations for one platform. Backends must be cheap to construct;
 * I/O happens in init()/methods.
 *
 * Normalized window shape:
 *   {id:number, app:string, title:string, x, y, width, height:number,
 *    focused:boolean, modal:boolean, window_type:string}
 *
 * Normalized window-state shape:
 *   {window, ax:{text,nodes,total,truncated,hash}, ax_tree_source:string,
 *    ax_tree:object, screenshots:[{bytes:Buffer, mime, width, height}],
 *    focused_modal?:object}
 */
import { ErrorCode, ComputerUseError } from "../../shared/errors.js";

export class Backend {
  /** @param {{log?: any}} [opts] */
  constructor(opts = {}) {
    this.log = opts.log;
    /** @type {string} */ this.id = "base";
    /** @type {boolean} */ this.native = false;
    this.capabilities = {
      windows: true,
      ax: true,
      screenshot: true,
      input: true,
      apps: true,
      clipboard: true,
    };
  }

  async init() {}
  async close() {}

  /** @returns {Promise<object[]>} */
  async listWindows() {
    throw new ComputerUseError("listWindows not implemented", { code: ErrorCode.UNSUPPORTED });
  }

  async getWindow(id) {
    const wins = await this.listWindows();
    return wins.find((w) => w.id === id) ?? null;
  }

  async getWindowState(_params) {
    throw new ComputerUseError("getWindowState not implemented", { code: ErrorCode.UNSUPPORTED });
  }

  async getScreenshot(_params) {
    throw new ComputerUseError("getScreenshot not implemented", { code: ErrorCode.UNSUPPORTED });
  }

  async listApps() {
    return [];
  }

  async launchApp(_app) {
    throw new ComputerUseError("launchApp not implemented", { code: ErrorCode.UNSUPPORTED });
  }

  async act(_action) {
    throw new ComputerUseError("act not implemented", { code: ErrorCode.UNSUPPORTED });
  }

  info() {
    return { id: this.id, native: this.native, capabilities: this.capabilities };
  }
}

/** Coerce a raw window record into the normalized shape. */
export function normalizeWindow(w) {
  if (!w || typeof w !== "object") return null;
  const id = Number(w.id ?? w.window_id ?? w.handle);
  if (!Number.isFinite(id)) return null;
  const num = (v) => (Number.isFinite(Number(v)) ? Number(v) : 0);
  return {
    id,
    app: String(w.app ?? w.app_id ?? w.class ?? ""),
    title: String(w.title ?? w.name ?? ""),
    x: num(w.x),
    y: num(w.y),
    width: num(w.width),
    height: num(w.height),
    focused: !!w.focused,
    modal: !!w.modal,
    window_type: String(w.window_type ?? w.type ?? "normal"),
  };
}
