//! The meeting tools for agents (decision 17): one MCP server at `POST /mcp`.
//!
//! [`tool`] names each tool and the token scopes that open it. [`calls`] runs one tool against
//! the meeting library. [`server`] speaks JSON-RPC and checks the token's scopes for each tool
//! before it runs. [`meeting_port`] is what the tools need from the library.

pub mod calls;
pub mod meeting_port;
pub mod server;
pub mod tool;
