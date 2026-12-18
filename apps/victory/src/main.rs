//! Bittersweet's Windows runtime runs under Proton on Linux.

#[cfg(windows)]
include!("windows.rs");

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!(
        "Cross-build victory for x86_64-pc-windows-msvc and run it with Proton. See README.md."
    );
    std::process::ExitCode::FAILURE
}
