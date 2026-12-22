//! Adapted from Sazory, sazory28/vodka-nomesh-lowspec f36ee5c (GPL-3.0).
//! Keep the full clamp and scratch allocation. Only omit trailing
//! ExecuteIndirect calls when the bound tile lists prove they are empty.
use super::*;
use crate::indirect::SPLIT;
use std::sync::OnceLock;

impl State {
    pub(super) fn dispatch_parts(&self, p: &HostPipeline) -> u32 {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        if !*ENABLED.get_or_init(|| {
            std::env::var("VICTORY_INDIRECT_ADAPTIVE_SPLIT").is_ok_and(|s| s.trim() == "1")
        }) {
            return SPLIT;
        }
        let Some(stage) = p.stages.first() else {
            return SPLIT;
        };
        let Some(layout) = tiles::tile_list(&stage.shader.hash, stage.translated().threads) else {
            return SPLIT;
        };
        let parts = self
            .split_groups(p, layout)
            .map_or(SPLIT, tiles::parts_for_groups);
        if parts < SPLIT {
            static FIRST: std::sync::Once = std::sync::Once::new();
            FIRST.call_once(|| {
                tracing::info!(
                    ?layout,
                    parts,
                    "adaptive indirect split shortened a dispatch"
                )
            });
        }
        parts
    }
    fn split_groups(&self, p: &HostPipeline, layout: tiles::TileList) -> Option<u64> {
        use ResourceType::{Srv, Uav};
        use tiles::TileList;
        let stage = p.stages.first()?.translated();
        // Table offsets in dwords, as in water_arguments. Never read a
        // partial heap slot or an entry absent from the current program.
        let view = |slot: u8, offset: u32, kind| {
            if !stage.used.iter().any(|u| {
                u.root == RootType::Table
                    && u.slot == slot
                    && u.kind == kind
                    && u.table_offset_dwords == offset
            }) {
                return None;
            }
            let &Root::Table(table) = self.roots_ref(true).get(usize::from(slot))? else {
                return None;
            };
            let heap = self.heap_of(table)?;
            let handle = table.checked_add(u64::from(offset) * 4)?;
            if heap.samplers() || heap.handle(heap.index(handle)?)? != handle {
                return None;
            }
            crate::descriptor::view(handle)
        };
        match layout {
            TileList::Gather => {
                // Full-rate metadata and flags, never the half-size UAV.
                let output = split_texture(view(1, 88, Uav)?, Uav)?;
                if split_texture(view(1, 64, Srv)?, Srv)? != output {
                    return None;
                }
                let mask = split_texture(view(0, 448, Srv)?, Srv)?;
                let list = split_buffer(&view(1, 8, Srv)?, Srv, 4)?;
                tiles::gather_groups(output, mask, list)
            }
            TileList::DecalReduce | TileList::DecalResolve => {
                // Reduce writes the list and masks only. Resolve also
                // writes the G-buffer at the visibility texel coordinates.
                let resolve = layout == TileList::DecalResolve;
                let offset = if resolve { 24 } else { 8 };
                let visibility = split_texture(view(1, offset, Srv)?, Srv)?;
                if resolve && split_texture(view(1, 48, Uav)?, Uav)? != visibility {
                    return None;
                }
                let masks = split_buffer(&view(1, offset + 8, Uav)?, Uav, 16)?;
                let list = split_buffer(&view(1, offset + 16, Uav)?, Uav, 4)?;
                tiles::decal_groups(visibility, list, masks)
            }
        }
    }
}
// Only a full-size single-slice view can identify the screen grid here.
fn split_extent(desc: &D3D12_RESOURCE_DESC) -> Option<(u32, u32)> {
    let limit = D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION;
    let width = u32::try_from(desc.Width).ok()?;
    (desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && desc.MipLevels != 0
        && (1..=limit).contains(&width)
        && (1..=limit).contains(&desc.Height))
    .then_some((width, desc.Height))
}

fn split_texture(view: View, kind: ResourceType) -> Option<(u32, u32)> {
    let view = crate::descriptor::host::placed_texture(&view).unwrap_or(view);
    let resource = match (kind, view) {
        (ResourceType::Srv, View::Shader(r, None))
        | (ResourceType::Uav, View::Unordered(r, 0, None)) => r,
        (ResourceType::Srv, View::Shader(r, Some(d)))
            if d[1] == D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32
                && d[4] == 0
                && d[5] != 0
                && d[6] == 0
                && d[7] == 0 =>
        {
            r
        }
        (ResourceType::Uav, View::Unordered(r, 0, Some(d)))
            if d[1] == D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32 && d[2] == 0 && d[3] == 0 =>
        {
            r
        }
        _ => return None,
    };
    let copy = crate::resource::host_copy_made(resource as This)?;
    // SAFETY: the shared copy retains the texture.
    split_extent(&unsafe { copy.texture.GetDesc() })
}

// Accept only the typed gather list or the raw/structured decal UAVs.
// Require a complete view starting at element zero, with no counter.
fn split_buffer(view: &View, kind: ResourceType, stride: u32) -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_UINT};
    let words: &[u32] = match (kind, view) {
        (ResourceType::Srv, View::Shader(_, Some(d)))
        | (ResourceType::Uav, View::Unordered(_, 0, Some(d))) => d,
        (ResourceType::Srv, View::Placed(false, r, d))
        | (ResourceType::Uav, View::Placed(true, r, d))
            if r[0] == D3D12_RESOURCE_DIMENSION_BUFFER.0 as u32 =>
        {
            d
        }
        _ => return None,
    };
    let valid = match kind {
        ResourceType::Srv => {
            words[1] == D3D12_SRV_DIMENSION_BUFFER.0 as u32
                && words[0] == DXGI_FORMAT_R32_UINT.0 as u32
                && words[4..6] == [0, 0]
                && words[7..9] == [0, 0]
        }
        ResourceType::Uav => {
            words[1] == D3D12_UAV_DIMENSION_BUFFER.0 as u32
                && words[2..4] == [0, 0]
                && words[6..8] == [0, 0]
                && ((words[0] == 0 && words[5] == stride && words[8] == 0)
                    || (words[0] == DXGI_FORMAT_R32_TYPELESS.0 as u32
                        && words[5] == 0
                        && words[8] == D3D12_BUFFER_UAV_FLAG_RAW.0 as u32))
        }
        _ => false,
    };
    if !valid {
        return None;
    }
    let (at, bytes) = crate::descriptor::host::buffer_range(view)?;
    let (base, size) = crate::descriptor::host::buffer_extent(view)?;
    (base != 0 && at == base && bytes != 0 && bytes <= size && base.checked_add(size).is_some())
        .then_some(bytes)
}
