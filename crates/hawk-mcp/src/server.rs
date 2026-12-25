//! The Model Context Protocol over a pair of streams, one JSON-RPC message per line.
//!
//! The server speaks two kinds of versions at once:
//!
//! - 2026-07-28 has no handshake: every request carries its version in `_meta`. A request that
//!   names an older version there is answered as that version says, because the older ones are
//!   in the list of versions that clients choose from.
//! - Up to 2025-11-25 a client starts with `initialize`; what it negotiates holds for all later
//!   requests without a version of their own. Until then such requests are refused, except
//!   `ping`.
//!
//! Where the protocol leaves a choice:
//!
//! - Only the capability `tools` is declared, and the list of tools never changes. So there is
//!   nothing to subscribe to, and `subscriptions/listen`, `resources/list`, `prompts/list` and
//!   the like are unknown methods (-32601).
//! - Batches exist only in 2025-03-26. After that version was negotiated, the messages of a
//!   batch are handled as if each had its own line, and answered one by one; `initialize` is
//!   not allowed in them. Otherwise a batch is refused (-32600).
//! - A cancelled call is never answered, and its id may be used again.
//! - When the input ends, the calls that still run are cancelled and not answered.

mod calls;
mod lines;
mod messages;

use std::io::{self, BufRead, Write};
use std::thread::{self, Scope};

use hawk_model::json::Json;

use crate::parse::parse;
use calls::{CallRequest, MAX_CALLS, Shared, guarded};
use lines::{Line, Lines, MAX_LINE};
use messages::{
    Era, Fault, LEGACY, META_CAPABILITIES, META_VERSION, answer, capabilities, server_info,
    versions,
};

/// What the server offers. The server itself knows nothing about disks.
pub trait Tools: Sync {
    /// How a model should use the tools.
    fn instructions(&self) -> String;

    /// The definitions for `tools/list`, always in the same order: objects with `name`,
    /// `title`, `description`, `inputSchema` and `annotations`.
    fn list(&self) -> Vec<Json>;

    /// Runs a tool. `arguments` is an object. May run on several threads at once.
    fn call(&self, name: &str, arguments: &Json, call: &dyn Call) -> Result<Json, ToolError>;
}

/// The connection of a running tool to the request that started it.
pub trait Call: Sync {
    /// Whether the client no longer wants the result or has gone away.
    fn is_cancelled(&self) -> bool;

    /// Reports progress if the client asked for it. `done` must grow; reports that come too
    /// quickly after each other or do not grow are dropped.
    fn progress(&self, done: u64, total: Option<u64>, message: &str);
}

/// Why a tool gave no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    /// There is no tool of this name.
    Unknown,
    /// A message from which the model can learn what to do differently.
    Failed(String),
}

/// Answers the client until `input` ends. Returns after all calls have ended, so a tool must
/// look at [`Call::is_cancelled`] often.
///
/// If the output breaks, all calls are cancelled at once and the error is returned. A read
/// that is waiting for the client cannot be interrupted, so that happens with the next line or
/// the end of the input; a client that is gone has closed the input as well.
pub fn serve(input: impl BufRead, output: impl Write + Send, tools: &dyn Tools) -> io::Result<()> {
    let shared = Shared::new(output, tools);
    let read = thread::scope(|scope| {
        let mut session = Session {
            shared: &shared,
            scope,
            negotiated: None,
        };
        let read = session.read(Lines::new(input, MAX_LINE));
        // Before the scope waits for the calls.
        shared.close();
        read
    });
    shared.outcome().and(read)
}

/// The side that reads. Everything but tool calls is answered right here.
struct Session<'scope, 'env, W> {
    shared: &'scope Shared<'env, W>,
    scope: &'scope Scope<'scope, 'env>,
    /// The version agreed on with `initialize`.
    negotiated: Option<&'static str>,
}

impl<W: Write + Send> Session<'_, '_, W> {
    fn read(&mut self, mut lines: Lines<impl BufRead>) -> io::Result<()> {
        while !self.shared.is_closing() {
            match lines.next()? {
                Line::Text(line) => self.line(&line),
                Line::TooLong => self.refuse(Fault::request(format!(
                    "The message is longer than {MAX_LINE} bytes"
                ))),
                Line::End => break,
            }
        }
        Ok(())
    }

    /// Answers something that has no id that could be read.
    fn refuse(&self, fault: Fault) {
        self.shared.send(&answer(None, Err(fault)));
    }

    fn line(&mut self, line: &[u8]) {
        if line.trim_ascii().is_empty() {
            return;
        }
        let Ok(text) = std::str::from_utf8(line) else {
            return self.refuse(Fault::parse("The message is not UTF-8"));
        };
        match parse(text) {
            Err(error) => self.refuse(Fault::parse(format!("The message is not JSON: {error}"))),
            Ok(Json::Array(batch)) => self.batch(&batch),
            Ok(message) => self.message(&message, false),
        }
    }

    fn batch(&mut self, batch: &[Json]) {
        if self.negotiated != Some("2025-03-26") {
            return self.refuse(Fault::request("Batches are not supported"));
        }
        if batch.is_empty() {
            return self.refuse(Fault::request("The batch is empty"));
        }
        for message in batch {
            self.message(message, true);
        }
    }

    fn message(&mut self, message: &Json, in_batch: bool) {
        let id = message.get("id");
        let valid_id = id.filter(|id| matches!(id, Json::String(_) | Json::Int(_)));
        let method = match message.get("method") {
            Some(Json::String(method)) => method,
            // The server never asks anything, so an answer is meant for nobody.
            None if message.get("result").or(message.get("error")).is_some() => return,
            _ => {
                let fault = Fault::request("The message is not a JSON-RPC request");
                return self.shared.send(&answer(valid_id, Err(fault)));
            }
        };
        if id.is_none() {
            return self.notification(method, message);
        }
        let Some(id) = valid_id else {
            return self.refuse(Fault::request("The id must be a string or an integer"));
        };
        let outcome = if message.get("jsonrpc") != Some(&Json::from("2.0")) {
            Err(Fault::request("jsonrpc must be \"2.0\""))
        } else if self.shared.is_open(id) {
            Err(Fault::request("A request with this id is still running"))
        } else if in_batch && method == "initialize" {
            Err(Fault::request("initialize must not be part of a batch"))
        } else {
            self.request(id, method, message.get("params"))
        };
        if let Some(outcome) = outcome.transpose() {
            self.shared.send(&answer(Some(id), outcome));
        }
    }

    /// Notifications are never answered, not even wrong ones. All but one, such as
    /// `notifications/initialized`, need no action.
    fn notification(&self, method: &str, message: &Json) {
        let params = message.get("params");
        if method == "notifications/cancelled"
            && let Some(id) = params.and_then(|params| params.get("requestId"))
        {
            self.shared.cancel(id);
        }
    }

    /// The result of a request, or nothing if a call was started that answers later.
    fn request(
        &mut self,
        id: &Json,
        method: &str,
        params: Option<&Json>,
    ) -> Result<Option<Json>, Fault> {
        if !matches!(params, None | Some(Json::Object(_))) {
            return Err(Fault::params("params must be an object"));
        }
        let meta = params.and_then(|params| params.get("_meta"));
        if !matches!(meta, None | Some(Json::Object(_))) {
            return Err(Fault::params("_meta must be an object"));
        }
        // These two come before a version is agreed on.
        let named = meta.is_some_and(|meta| meta.get(META_VERSION).is_some());
        if !named && method == "initialize" {
            return self.initialize(params).map(Some);
        }
        if !named && method == "ping" {
            return Ok(Some(Json::object([])));
        }
        let era = self.era(meta)?;
        let tools = self.shared.tools;
        match (method, era) {
            ("ping", Era::Legacy(_)) => Ok(Some(Json::object([]))),
            ("server/discover", Era::Modern) => {
                let instructions = guarded(|| tools.instructions())?;
                Ok(Some(era.cacheable(Json::object([
                    ("supportedVersions", versions()),
                    ("capabilities", capabilities()),
                    ("instructions", instructions.into()),
                ]))))
            }
            ("tools/list", _) => {
                let cursor = params.and_then(|params| params.get("cursor"));
                if !matches!(cursor, None | Some(Json::Null)) {
                    return Err(Fault::params("Unknown cursor: the list has only one page"));
                }
                let list = guarded(|| tools.list())?;
                Ok(Some(era.cacheable(Json::object([("tools", list.into())]))))
            }
            ("tools/call", _) => self.call(id, era, params, meta),
            _ => Err(Fault::method(method)),
        }
    }

    /// Which version a request is to be read as.
    fn era(&self, meta: Option<&Json>) -> Result<Era, Fault> {
        let field = |key| meta.and_then(|meta| meta.get(key));
        let era = match (field(META_VERSION), self.negotiated) {
            (Some(Json::String(version)), _) => {
                Era::of(version).ok_or_else(|| Fault::version(version))?
            }
            (Some(_), _) => {
                return Err(Fault::params(format!("{META_VERSION} must be a string")));
            }
            (None, Some(version)) => Era::Legacy(version),
            (None, None) => {
                return Err(Fault::params(format!(
                    "{META_VERSION} is missing in _meta, and there was no initialize"
                )));
            }
        };
        if era == Era::Modern && !matches!(field(META_CAPABILITIES), Some(Json::Object(_))) {
            return Err(Fault::params(format!(
                "{META_CAPABILITIES} must be an object in _meta"
            )));
        }
        Ok(era)
    }

    fn initialize(&mut self, params: Option<&Json>) -> Result<Json, Fault> {
        let Some(Json::String(requested)) = params.and_then(|p| p.get("protocolVersion")) else {
            return Err(Fault::params("protocolVersion must be a string"));
        };
        let version = match Era::of(requested) {
            Some(Era::Legacy(version)) => version,
            // The client decides whether it can live with this one.
            _ => {
                let [latest, ..] = LEGACY;
                latest
            }
        };
        let tools = self.shared.tools;
        let instructions = guarded(|| tools.instructions())?;
        self.negotiated = Some(version);
        Ok(Json::object([
            ("protocolVersion", version.into()),
            ("capabilities", capabilities()),
            ("serverInfo", server_info()),
            ("instructions", instructions.into()),
        ]))
    }

    /// Starts a tool on its own thread, so that the client can cancel it.
    fn call(
        &self,
        id: &Json,
        era: Era,
        params: Option<&Json>,
        meta: Option<&Json>,
    ) -> Result<Option<Json>, Fault> {
        let field = |key| params.and_then(|params| params.get(key));
        let Some(Json::String(name)) = field("name") else {
            return Err(Fault::params("name must be a string"));
        };
        let arguments = match field("arguments") {
            // Some clients write null for a tool without arguments.
            None | Some(Json::Null) => Json::object([]),
            Some(arguments @ Json::Object(_)) => arguments.clone(),
            Some(_) => return Err(Fault::params("arguments must be an object")),
        };
        let token = meta.and_then(|meta| meta.get("progressToken"));
        let request = CallRequest {
            era,
            name: name.clone(),
            arguments,
            token: token
                .filter(|token| matches!(token, Json::String(_) | Json::Int(_)))
                .cloned(),
        };
        let Some(flight) = self.shared.enter(id) else {
            return Ok(Some(era.tool_failure(format!(
                "{MAX_CALLS} calls are running already. Wait for one to end, then try again."
            ))));
        };
        let shared = self.shared;
        let running = flight.clone();
        let started = thread::Builder::new()
            .name("tool".to_string())
            .spawn_scoped(self.scope, move || shared.run(&running, request));
        if started.is_err() {
            shared.leave(&flight);
            return Err(Fault::internal());
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
