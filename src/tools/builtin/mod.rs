//! Built-in tools that ship with BMO.
//!
//! Each tool lives in its own submodule so adding a new one doesn't
//! touch unrelated code. Concrete tools are registered in `main.rs`
//! from this namespace. The dispatcher in `crate::tools::dispatch`
//! is tool-agnostic — anything implementing `crate::tools::Tool`
//! works.

pub mod get_time;
pub mod time_narration;
