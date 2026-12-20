/**
 * Typed errors shared by daemon, CLI, MCP server and SDK.
 */
export const ErrorCode = Object.freeze({
  PARSE_ERROR: "parse_error",
  INVALID_REQUEST: "invalid_request",
  METHOD_NOT_FOUND: "method_not_found",
  INVALID_PARAMS: "invalid_params",
  INTERNAL: "internal_error",
  BACKEND_UNAVAILABLE: "backend_unavailable",
  WINDOW_NOT_FOUND: "window_not_found",
  ACTION_FAILED: "action_failed",
  UNSUPPORTED: "unsupported",
  POLICY_DENIED: "policy_denied",
  CANCELLED: "cancelled",
  TIMEOUT: "timeout",
  DAEMON_UNAVAILABLE: "daemon_unavailable",
});

const RPC_CODE_BY_ERROR = {
  [ErrorCode.PARSE_ERROR]: -32700,
  [ErrorCode.INVALID_REQUEST]: -32600,
  [ErrorCode.METHOD_NOT_FOUND]: -32601,
  [ErrorCode.INVALID_PARAMS]: -32602,
  [ErrorCode.INTERNAL]: -32603,
};

export class ComputerUseError extends Error {
  /**
   * @param {string} message
   * @param {{code?: string, rpcCode?: number, data?: any, cause?: any}} [opts]
   */
  constructor(message, opts = {}) {
    super(message, opts.cause ? { cause: opts.cause } : undefined);
    this.name = "ComputerUseError";
    this.code = opts.code ?? ErrorCode.INTERNAL;
    this.rpcCode = opts.rpcCode ?? RPC_CODE_BY_ERROR[this.code] ?? -32000;
    this.data = opts.data;
  }

  toPayload() {
    return { code: this.code, message: this.message, ...(this.data !== undefined ? { data: this.data } : {}) };
  }
}

/** Convert anything thrown into an RPC error object. */
export function toRpcError(err) {
  if (err instanceof ComputerUseError) {
    return { code: err.rpcCode, message: err.message, data: err.toPayload() };
  }
  const message = err && err.message ? String(err.message) : String(err);
  return { code: -32603, message, data: { code: ErrorCode.INTERNAL, message } };
}

export function isComputerUseError(e) {
  return e instanceof ComputerUseError;
}
