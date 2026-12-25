//! What the answers look like in the different versions of the protocol.

use hawk_model::json::Json;

/// The version without a handshake: each request says in its `_meta` how it is to be read.
pub const MODERN: &str = "2026-07-28";

/// The versions that start with `initialize`, the latest first.
pub const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
pub const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const UNSUPPORTED_VERSION: i64 = -32022;

/// How long a client may keep the list of tools. It changes only with a new version of the
/// program, which a client that starts the server anew should notice soon.
const CACHE_MS: u64 = 300_000;

/// The version that applies to one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Era {
    Modern,
    /// One of [`LEGACY`].
    Legacy(&'static str),
}

impl Era {
    pub fn of(version: &str) -> Option<Self> {
        if version == MODERN {
            return Some(Self::Modern);
        }
        let known = LEGACY.into_iter().find(|known| *known == version);
        known.map(Self::Legacy)
    }

    /// Adds to a result what this version wants in every result.
    pub fn result(self, result: Json) -> Json {
        match (self, result) {
            (Self::Modern, Json::Object(mut entries)) => {
                entries.push(("resultType".into(), "complete".into()));
                let meta = Json::object([(META_SERVER, server_info())]);
                entries.push(("_meta".into(), meta));
                Json::Object(entries)
            }
            (_, result) => result,
        }
    }

    /// Like [`Era::result`], for the results that a client may keep.
    ///
    /// They are `private` because the instructions may name folders of this user.
    pub fn cacheable(self, result: Json) -> Json {
        match (self, self.result(result)) {
            (Self::Modern, Json::Object(mut entries)) => {
                entries.push(("ttlMs".into(), CACHE_MS.into()));
                entries.push(("cacheScope".into(), "private".into()));
                Json::Object(entries)
            }
            (_, result) => result,
        }
    }

    /// The result of a tool that worked.
    pub fn tool_result(self, value: Json) -> Json {
        let mut entries = text_content(value.to_string(), false);
        // Versions compare like the dates they are. Before 2026 only objects were allowed.
        let structured = match self {
            Self::Modern => true,
            Self::Legacy(version) => version >= "2025-06-18" && matches!(value, Json::Object(_)),
        };
        if structured {
            entries.push(("structuredContent".into(), value));
        }
        self.result(Json::Object(entries))
    }

    /// The result of a tool that failed, for the model to read.
    pub fn tool_failure(self, message: String) -> Json {
        self.result(Json::Object(text_content(message, true)))
    }
}

fn text_content(text: String, is_error: bool) -> Vec<(String, Json)> {
    let text = Json::object([("type", "text".into()), ("text", text.into())]);
    vec![
        ("content".into(), Json::Array(vec![text])),
        ("isError".into(), is_error.into()),
    ]
}

pub fn server_info() -> Json {
    Json::object([
        ("name", "spacehawk".into()),
        ("version", env!("CARGO_PKG_VERSION").into()),
    ])
}

/// Tools and nothing else. The list never changes, so `listChanged` is not declared.
pub fn capabilities() -> Json {
    Json::object([("tools", Json::object([]))])
}

pub fn versions() -> Json {
    let all = std::iter::once(MODERN).chain(LEGACY);
    Json::Array(all.map(Json::from).collect())
}

/// Why a request gets an error instead of a result.
#[derive(Debug)]
pub struct Fault {
    code: i64,
    message: String,
    data: Option<Json>,
}

impl Fault {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn parse(message: impl Into<String>) -> Self {
        Self::new(PARSE_ERROR, message)
    }

    pub fn request(message: impl Into<String>) -> Self {
        Self::new(INVALID_REQUEST, message)
    }

    pub fn method(name: &str) -> Self {
        Self::new(
            METHOD_NOT_FOUND,
            format!("Method not found: {}", short(name)),
        )
    }

    pub fn params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    pub fn tool(name: &str) -> Self {
        Self::params(format!("Unknown tool: {}", short(name)))
    }

    /// Says nothing about the cause; that is for the log.
    pub fn internal() -> Self {
        Self::new(INTERNAL_ERROR, "Internal error")
    }

    pub fn version(requested: &str) -> Self {
        Self {
            data: Some(Json::object([
                ("supported", versions()),
                ("requested", requested.into()),
            ])),
            ..Self::new(UNSUPPORTED_VERSION, "Unsupported protocol version")
        }
    }
}

/// Names come from the client and may be as long as a message.
fn short(name: &str) -> String {
    name.chars().take(100).collect()
}

/// The answer to a request. Without an id that could be read, the answer has none either: the
/// schema of the protocol does not allow the `null` of plain JSON-RPC.
pub fn answer(id: Option<&Json>, outcome: Result<Json, Fault>) -> Json {
    let mut entries = vec![("jsonrpc".to_string(), Json::from("2.0"))];
    if let Some(id) = id {
        entries.push(("id".into(), id.clone()));
    }
    entries.push(match outcome {
        Ok(result) => ("result".into(), result),
        Err(fault) => {
            let mut error = vec![
                ("code".to_string(), Json::from(fault.code)),
                ("message".into(), fault.message.into()),
            ];
            error.extend(fault.data.map(|data| ("data".into(), data)));
            ("error".into(), Json::Object(error))
        }
    });
    Json::Object(entries)
}
