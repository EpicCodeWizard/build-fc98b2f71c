//! The MCP face of iphone-mcp: tools, their schemas and texts, and the stdio shim that passes
//! each call to the observer.

mod alias;
mod asking;
pub mod help;
mod old;
pub mod remote;
pub mod render;
pub mod schema;
mod shim;
pub mod table;
pub mod text;
pub mod tools;

pub use shim::{Link, run};
