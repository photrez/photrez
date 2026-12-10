//! # photrez-agent - headless document operations
//!
//! Owns: the operation surface shared by the MCP adapter, the live CLI and the
//! editor bridge, plus the MCP server binary. It never starts GPUI.
//!
//! Must not own: the GUI, its state, or the display seam. Those stay in
//! `photrez`, which reaches this crate for headless operations.

pub mod agent;
