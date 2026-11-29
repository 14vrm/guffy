//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

// The Linux build includes shared object models and policy helpers, while
// their D3D12 callers are intentionally compiled only on Windows.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
mod ambient;
#[cfg(all(windows, feature = "diagnostics"))]
mod capture;
pub mod console;
#[cfg(any(windows, test))]
mod content;
#[cfg(all(windows, feature = "diagnostics"))]
mod copystat;
pub mod descriptor;
pub mod device;
#[cfg(windows)]
mod draw;
pub mod dxgi;
#[cfg(windows)]
pub mod ffx;
pub mod fence;
pub mod frame;
#[cfg(windows)]
mod host;
#[cfg(all(windows, feature = "diagnostics"))]
mod material_trace;
#[cfg(windows)]
mod indirect;
#[cfg(windows)]
mod inplace;
pub mod list;
pub mod object;
pub mod pipeline;
#[cfg(windows)]
mod primitive;
#[cfg(any(windows, test))]
mod refresh_coverage;
pub mod query;
pub mod queue;
pub mod resource;
pub mod root;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
pub mod shader_cache;
#[cfg(windows)]
mod memory;
#[cfg(windows)]
mod mesh_indirect;
#[cfg(windows)]
mod shadow;
pub mod signature;
#[cfg(windows)]
mod texture;
#[cfg(windows)]
mod texback;
#[cfg(windows)]
mod watch;

#[cfg(windows)]
pub use host::on_failure;
#[cfg(windows)]
pub use inplace::{title_memory_freeing, title_memory_section, title_memory_view};
#[cfg(windows)]
pub use watch::{
    open_title_memory_for_write, title_memory_reading, title_memory_remapped, title_memory_remapping,
    title_memory_written, writing as kernel_will_write,
};

/// Build the runtime's indirect helper pipelines on the selected adapter
/// without opening any title files.
#[cfg(windows)]
pub fn check_mesh_helpers() -> anyhow::Result<()> {
    use anyhow::Context;
    anyhow::ensure!(host::host().is_some(), "could not initialize the host D3D12 device");
    let clamp = indirect::check_helper().context("could not build the indirect argument clamp");
    let converter =
        mesh_indirect::check_helper().context("could not build the mesh argument converter");
    match (clamp, converter) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(clamp), Err(converter)) => anyhow::bail!("{clamp:#}; {converter:#}"),
    }
}
