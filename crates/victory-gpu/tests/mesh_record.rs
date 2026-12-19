// Exercise the platform-independent command decisions on native Linux CI.
#[cfg(not(windows))]
#[path = "../src/mesh_emu/record.rs"]
mod record;
