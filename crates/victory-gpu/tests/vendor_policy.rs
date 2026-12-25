// The renderer crate is Windows-only. Exercise the same source checks on Linux.
#![cfg(not(windows))]

#[path = "support/vendor_policy.rs"]
mod vendor_policy;
