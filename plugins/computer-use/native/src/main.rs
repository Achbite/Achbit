//! Native desktop executor only: no model, Agent Loop, permissions policy or Session state.
#[cfg(target_os = "macos")]
mod driver;
#[cfg(target_os = "macos")]
mod indicator;
#[cfg(any(target_os = "macos", test))]
mod mac_observation;
#[cfg(any(windows, target_os = "macos", test))]
mod observation_output;
#[cfg_attr(not(windows), allow(dead_code))]
mod protocol;
#[cfg(target_os = "macos")]
mod runtime;
#[cfg(target_os = "macos")]
mod sharing;
#[cfg(any(target_os = "macos", windows, test))]
mod value_verification;
#[cfg(windows)]
mod win;
#[cfg(target_os = "macos")]
mod window_identity;
// Exercise the same Windows marker math/expiry on headless build hosts.
#[cfg(all(test, not(windows)))]
#[path = "win/pointer.rs"]
mod windows_pointer_tests;

#[cfg(target_os = "macos")]
fn main() {
    if let Err(error) = runtime::run() {
        eprintln!("computer_use_start_failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn main() {
    if let Err(error) = win::run() {
        eprintln!("computer_use_start_failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn main() {
    eprintln!("Native Computer Use currently requires macOS or Windows.");
    std::process::exit(1);
}
