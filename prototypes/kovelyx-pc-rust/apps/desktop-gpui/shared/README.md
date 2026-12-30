# Shared desktop services

The native tracking, Watch Party and subtitle adapters include these existing Rust
implementations directly. They were moved out of the retired desktop client's
source tree so the native app does not depend on a WebView package. The tracking
adapter supplies the original host API names; it does not link the Tauri runtime.
