//! Query only the console association of the exact disposable application PID.
//! https://learn.microsoft.com/en-us/windows/console/attachconsole
#![windows_subsystem = "windows"]

use std::process::ExitCode;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AttachConsole(process_id: u32) -> i32;
    fn FreeConsole() -> i32;
    fn GetLastError() -> u32;
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(pid) = args
        .next()
        .and_then(|value| value.to_str()?.parse::<u32>().ok())
    else {
        return ExitCode::from(5);
    };
    // Reject AttachConsole's special parent selector, zero and extra args.
    if pid == 0 || pid == u32::MAX || pid == std::process::id() || args.next().is_some() {
        return ExitCode::from(5);
    }
    // SAFETY: AttachConsole takes the exact parent-validated target PID. This
    // inspector has a GUI subsystem and never allocates a console. If attached,
    // FreeConsole detaches only this inspector, not the target or its console.
    unsafe {
        if AttachConsole(pid) != 0 {
            let _ = FreeConsole();
            return ExitCode::from(3); // target console exists: negative proof
        }
        // Read Win32 last error immediately, before any other API call.
        match GetLastError() {
            6 => ExitCode::SUCCESS,  // ERROR_INVALID_HANDLE: target has no console
            5 => ExitCode::from(4),  // ERROR_ACCESS_DENIED: inconclusive
            87 => ExitCode::from(6), // ERROR_INVALID_PARAMETER: target missing
            _ => ExitCode::from(7),  // every other error: inconclusive
        }
    }
}
