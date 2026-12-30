//! External stream engines (Debrid, P2P, media servers, Usenet) for NuvioDesktop-rs.
//!
//! Pure Rust — zero `tauri`, `wry`, or `tao` dependencies.

pub mod cloud_library;
pub mod debrid;
pub mod p2p;
pub mod plugins;
mod plugins_dom;
pub mod servers;
pub mod usenet;
