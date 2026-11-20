//! The meeting tools for agents (decision 17): one MCP server at `POST /mcp`.
//!
//! [`tool`] names each tool and the token scopes that open it. [`calls`] runs one tool against
//! the meeting library ([`crate::library_port`]), and [`search`] runs `search_meetings`.
//! [`server`] serves MCP through `rmcp` and checks the token's scopes for each tool before it
//! runs. [`views`] is the JSON the tools return.

pub mod calls;
mod search;
pub mod server;
pub mod tool;
mod views;
