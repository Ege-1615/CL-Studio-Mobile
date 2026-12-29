//! WL Studio's plugin bridge. A phone can't load a Windows plugin: its processor and its system are others. Wine and
//! Box64 run Windows programs there, so a small one, `wl-bridge.exe` ([`server`]), loads the plugins, and the app plays
//! them through a local connection ([`client`]): notes, params and sound go over it, a block at a time. The editors do
//! not: the rack card's own controls set the params.

#[cfg(unix)]
pub mod client;
pub mod files;
#[cfg(any(windows, target_os = "linux"))]
pub mod server;
pub mod wire;
