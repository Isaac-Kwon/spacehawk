#![forbid(unsafe_code)]

//! A read-only MCP server (Model Context Protocol) that lets an AI client look at what fills
//! a drive.
//!
//! The client starts `hawk mcp` and talks to it over standard input and output. Nothing
//! listens on a network, and no tool deletes, moves or writes anything.
//!
//! - [`parse`]: requests into [`hawk_model::json::Json`]
//! - [`server`]: the protocol, independent of what the tools do
//! - [`access`]: which folders may be scanned
//! - [`scans`]: scans that run in the background and stay in memory under an id
//! - [`tools`]: the tools and their results

pub mod access;
pub mod parse;
pub mod scans;
pub mod server;
pub mod tools;

#[cfg(test)]
mod test_rng;

use std::io;
use std::path::PathBuf;

/// Serves one client on standard input and output until it closes the input.
///
/// `allowed` limits scans to these folders; empty means every local folder.
pub fn run(allowed: &[PathBuf]) -> Result<(), String> {
    let access = access::Access::new(allowed)?;
    let tools = tools::HawkTools::new(access);
    server::serve(io::stdin().lock(), io::stdout(), &tools)
        .map_err(|error| format!("cannot talk to the client: {error}"))
}
