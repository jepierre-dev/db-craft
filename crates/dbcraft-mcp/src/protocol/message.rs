use serde_json::{json, Map, Value};

pub(crate) const PARSE_ERROR: i32 = -32700;
pub(crate) const INVALID_REQUEST: i32 = -32600;
pub(crate) const METHOD_NOT_FOUND: i32 = -32601;
pub(crate) const INVALID_PARAMS: i32 = -32602;
pub(crate) const UNSUPPORTED_VERSION: i32 = -32022;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Request {
    /// A string or an integer.
    pub id: Value,
    pub method: String,
    pub params: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RpcError {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn unknown_method(method: &str) -> Self {
        let method: String = method.chars().take(100).collect();
        Self::new(METHOD_NOT_FOUND, format!("Método desconocido: {method}"))
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(INVALID_REQUEST, message)
    }

    pub fn internal() -> Self {
        Self::new(-32603, "Error interno del servidor")
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    /// `id` is `None` when it could not be read.
    pub fn into_response(self, id: Option<Value>) -> Value {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(data) = self.data {
            error["data"] = data;
        }
        let mut response = json!({ "jsonrpc": "2.0", "error": error });
        if let Some(id) = id {
            response["id"] = id;
        }
        response
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Incoming {
    Request(Request),
    /// Identifier of the request to stop.
    Cancel(Value),
    /// Notifications without a meaning here, and answers to questions never asked.
    Ignored,
    Invalid(Option<Value>, RpcError),
}

pub(crate) fn parse(line: &[u8]) -> Incoming {
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        let error = RpcError::new(PARSE_ERROR, "El mensaje no es JSON válido");
        return Incoming::Invalid(None, error);
    };
    let invalid = |id, reason: &str| {
        let error = RpcError::new(INVALID_REQUEST, reason);
        Incoming::Invalid(id, error)
    };
    let Value::Object(mut message) = message else {
        return invalid(None, "Cada mensaje debe ser un único objeto JSON");
    };
    let id = message.remove("id");
    let is_valid_id = |id: &Value| id.is_string() || id.is_i64() || id.is_u64();
    let readable_id = id.clone().filter(is_valid_id);
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid(readable_id, "Falta \"jsonrpc\": \"2.0\"");
    }
    let method = match message.remove("method") {
        Some(Value::String(method)) => method,
        Some(_) => return invalid(readable_id, "El método debe ser un texto"),
        None if message.contains_key("result") || message.contains_key("error") => {
            return Incoming::Ignored;
        }
        None => return invalid(readable_id, "Falta el método"),
    };
    let params = match message.remove("params") {
        None => Map::new(),
        Some(Value::Object(params)) => params,
        Some(_) if id.is_none() => return Incoming::Ignored,
        Some(_) => return invalid(readable_id, "Los parámetros deben ser un objeto"),
    };
    match id {
        None if method == "notifications/cancelled" => match params.get("requestId") {
            Some(id) if is_valid_id(id) => Incoming::Cancel(id.clone()),
            _ => Incoming::Ignored,
        },
        None => Incoming::Ignored,
        Some(id) if is_valid_id(&id) => Incoming::Request(Request { id, method, params }),
        Some(_) => invalid(None, "El identificador debe ser un texto o un entero"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_requests_cancellations_and_noise_apart() {
        let request = parse(br#"{"jsonrpc":"2.0","id":"a","method":"x","params":{"b":1}}"#);
        let Incoming::Request(request) = request else {
            panic!("{request:?}");
        };
        assert_eq!((request.id, request.method.as_str()), (json!("a"), "x"));
        assert_eq!(request.params["b"], 1);

        let cancel =
            br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#;
        assert_eq!(parse(cancel), Incoming::Cancel(json!(7)));
        for text in [
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        ] {
            assert_eq!(parse(text.as_bytes()), Incoming::Ignored, "{text}");
        }
    }

    #[test]
    fn malformed_messages_are_answered_with_their_identifier_if_it_has_one() {
        for (text, id, code) in [
            ("{", None, PARSE_ERROR),
            ("[]", None, INVALID_REQUEST),
            (r#"{"id":1,"method":"x"}"#, Some(json!(1)), INVALID_REQUEST),
            (
                r#"{"jsonrpc":"2.0","id":2}"#,
                Some(json!(2)),
                INVALID_REQUEST,
            ),
            (
                r#"{"jsonrpc":"2.0","id":null,"method":"x"}"#,
                None,
                INVALID_REQUEST,
            ),
            (
                r#"{"jsonrpc":"2.0","id":1.5,"method":"x"}"#,
                None,
                INVALID_REQUEST,
            ),
            (
                r#"{"jsonrpc":"2.0","id":3,"method":"x","params":[]}"#,
                Some(json!(3)),
                INVALID_REQUEST,
            ),
        ] {
            let Incoming::Invalid(found, error) = parse(text.as_bytes()) else {
                panic!("{text} was accepted");
            };
            assert_eq!((found, error.code), (id, code), "{text}");
        }
        let nested = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert!(matches!(
            parse(nested.as_bytes()),
            Incoming::Invalid(None, _)
        ));
    }
}
