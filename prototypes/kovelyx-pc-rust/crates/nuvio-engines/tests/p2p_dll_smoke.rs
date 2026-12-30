#[cfg(any(windows, target_os = "linux"))]
use nuvio_engines::p2p::EngineApi;
#[cfg(any(windows, target_os = "linux"))]
use std::path::Path;

#[cfg(windows)]
#[test]
fn loads_staged_nuvio_engine_0_1_9_if_present() {
    let staged = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-natives/nuvio_engine.dll");
    if !staged.is_file() {
        eprintln!("skipped: nuvio_engine.dll not staged at {}", staged.display());
        return;
    }
    let api = EngineApi::load(&staged).expect("nuvio_engine 0.1.9 should pass the API version check");
    assert_eq!(api.version(), "0.1.9");
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn loads_sibling_nuvio_engine_dll_if_present() {
    // The sibling `NuvioDesktop` checkout, next to this repository.
    let dll = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../NuvioDesktop/composeApp/src/desktopMain/native/windows/engine/nuvio_engine.dll");
    if !dll.is_file() {
        eprintln!("skipped: sibling nuvio_engine.dll not found at {}", dll.display());
        return;
    }
    let api = EngineApi::load(&dll).expect("nuvio_engine.dll should load with API v3");
    let version = api.version();
    assert!(!version.is_empty(), "version string should not be empty");
}

#[cfg(target_os = "linux")]
#[test]
fn linux_engine_does_not_search_for_relative_library_names() {
    use nuvio_engines::p2p::P2pError;
    let error = EngineApi::load(Path::new("libnuvio_engine.so")).err();
    assert!(matches!(error, Some(P2pError::LibraryUnavailable(s)) if s.contains("absolute")));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "set NUVIO_ENGINE_PATH to the trusted Linux libnuvio_engine.so"]
fn linux_engine_elf_accepts_api_v3_structs_offline() {
    use nuvio_engines::p2p::ffi::*;

    let path = std::env::var_os("NUVIO_ENGINE_PATH").expect("NUVIO_ENGINE_PATH");
    let api = EngineApi::load(Path::new(&path)).expect("Nuvio Engine API v3");
    assert!(!api.version().is_empty());

    // Validate the sized ABI entry points without creating a session, opening a
    // socket or contacting trackers.
    macro_rules! check_init {
        ($init:ident, $ty:ty) => {{
            let size = std::mem::size_of::<$ty>() as u32;
            // SAFETY: these repr(C) types contain only numbers, pointers and byte
            // arrays. The initializer receives exactly the allocated size.
            let mut raw: $ty = unsafe { std::mem::zeroed() };
            unsafe { (api.$init)(&mut raw, size) };
            assert_eq!(raw.struct_size, size, stringify!($ty));
        }};
    }
    check_init!(config_init_sized, NuvioEngineConfigC);
    check_init!(torrent_request_init_sized, NuvioEngineTorrentRequestC);
    check_init!(event_init_sized, NuvioEngineEventC);
    check_init!(stream_request_init_sized, NuvioEngineStreamRequestC);
    check_init!(stats_init_sized, NuvioEngineStatsC);
    check_init!(stream_stats_init_sized, NuvioEngineStreamStatsC);
}
