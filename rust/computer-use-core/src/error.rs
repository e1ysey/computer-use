use std::fmt;
use serde_json::Value;

/// Typed error codes shared by daemon, CLI, MCP server and SDK (mirrors src/shared/errors.js).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    ParseError,
    InvalidRequest,
    MethodNotFound,
    InvalidParams,
    Internal,
    BackendUnavailable,
    WindowNotFound,
    ActionFailed,
    Unsupported,
    PolicyDenied,
    Cancelled,
    Timeout,
    DaemonUnavailable,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::ParseError => "parse_error",
            ErrorCode::InvalidRequest => "invalid_request",
            ErrorCode::MethodNotFound => "method_not_found",
            ErrorCode::InvalidParams => "invalid_params",
            ErrorCode::Internal => "internal_error",
            ErrorCode::BackendUnavailable => "backend_unavailable",
            ErrorCode::WindowNotFound => "window_not_found",
            ErrorCode::ActionFailed => "action_failed",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::PolicyDenied => "policy_denied",
            ErrorCode::Cancelled => "cancelled",
            ErrorCode::Timeout => "timeout",
            ErrorCode::DaemonUnavailable => "daemon_unavailable",
        }
    }

    pub fn default_rpc_code(self) -> i64 {
        match self {
            ErrorCode::ParseError => -32700,
            ErrorCode::InvalidRequest => -32600,
            ErrorCode::MethodNotFound => -32601,
            ErrorCode::InvalidParams => -32602,
            ErrorCode::Internal => -32603,
            _ => -32000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ComputerUseError {
    pub code: String,
    pub rpc_code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl ComputerUseError {
    pub fn new(code: ErrorCode, msg: impl Into<String>) -> Self {
        ComputerUseError {
            code: code.as_str().to_string(),
            rpc_code: code.default_rpc_code(),
            message: msg.into(),
            data: None,
        }
    }

    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidParams, msg)
    }

    pub fn with_rpc_code(mut self, rpc: i64) -> Self {
        self.rpc_code = rpc;
        self
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// `{code, message, data?}` payload (the `error.data` object on the wire).
    pub fn payload(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("code".into(), Value::String(self.code.clone()));
        obj.insert("message".into(), Value::String(self.message.clone()));
        if let Some(d) = &self.data {
            obj.insert("data".into(), d.clone());
        }
        Value::Object(obj)
    }

    /// `{code: rpc_code, message, data: payload}` (JSON-RPC error object).
    pub fn to_rpc(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("code".into(), Value::Number(self.rpc_code.into()));
        obj.insert("message".into(), Value::String(self.message.clone()));
        obj.insert("data".into(), self.payload());
        Value::Object(obj)
    }
}

impl fmt::Display for ComputerUseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ComputerUseError {}

pub type ComputerUseResult<T> = Result<T, ComputerUseError>;
