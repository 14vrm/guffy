//! Mesh shader emulation (`cs_6_6` + generated unpack `vs_6_6`) for SM 6.6
//! GPUs that lack hardware mesh shaders (`D3D12_MESH_SHADER_TIER_NOT_SUPPORTED`),
//! such as NVIDIA Volta (V100), Pascal (GTX 10xx), and AMD RDNA1 (RX 5000).
//!
//! An emulated mesh shader compiles as a compute shader (`cs_6_6`) with the
//! aligned console threadgroup size `[threads, 1, 1]` and LDS, writing packed
//! primitive indices, per-vertex attributes (`OSG1`), and per-primitive
//! attributes (`PSG1`) into a fixed-stride per-group slice of a raw UAV buffer
//! at `u0, space 3` ([`super::MESH_EMU_SPACE`]):
//!
//! ```text
//! group g (byte offset = g * group_bytes):
//!   [0 .. index_bytes)                 max_primitives x u32 (9-bit v0 | v1<<10 | v2<<20 | edge_flags | cull<<31)
//!   [index_bytes .. prim_offset_bytes) max_vertices x vertex_dwords x u32
//!   [prim_offset_bytes .. group_bytes) max_primitives x prim_dwords x u32
//! ```
//!
//! [`unpack_vertex_shader`] generates the matching `vs_6_6` that reads that raw
//! buffer at `t0, space 3` by `SV_VertexID`, culls bit-31 primitives via finite
//! off-screen positions, and emits every vertex and per-primitive attribute in
//! the exact signature layout the title's pixel shader (`ps_6_6`) expects.

use std::collections::BTreeMap;

use super::bitcode::{Attr, Bin, Cast, Term, V, pred};
use super::container::SigElement;
use super::shader::Shader;
use crate::ShaderError;
use crate::dxbc::{Container, FourCC, u32_at};

/// Sentinel `base_group` value in `b0, space 3` telling an emulated mesh
/// compute shader that reads `SV_GroupID` to look up its per-record group ID
/// in the `slot_map` raw SRV (`t0, space 3`).
pub const INDIRECT_SLOT_MAP_FLAG: u32 = u32::MAX;

/// One vertex or per-primitive attribute stored in the emulated mesh buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshOutput {
    pub name: String,
    pub index: u32,
    pub kind: u8,
    pub comp: u8,
    pub interp: u8,
    pub row: Option<u32>,
    pub col: u8,
    pub cols: u8,
    /// Dword offset of channel 0 from the start of a vertex or primitive record.
    pub dword_offset: u32,
}

/// Memory layout and metadata emitted by an emulated mesh compute shader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshEmu {
    pub threads: u32,
    pub max_vertices: u32,
    pub max_primitives: u32,
    pub vertex_dwords: u32,
    pub prim_dwords: u32,
    pub reads_group_id: bool,
    pub vertex_outputs: Vec<MeshOutput>,
    pub prim_outputs: Vec<MeshOutput>,
}

impl MeshEmu {
    /// Bytes reserved per group for packed primitive index words.
    pub fn index_bytes(&self) -> u32 {
        self.max_primitives * 4
    }

    /// Byte offset of vertex attribute records within one group slice.
    pub fn vertex_offset_bytes(&self) -> u32 {
        self.index_bytes()
    }

    /// Stride in bytes of one vertex record.
    pub fn vertex_stride_bytes(&self) -> u32 {
        self.vertex_dwords * 4
    }

    /// Byte offset of per-primitive attribute records within one group slice.
    pub fn prim_offset_bytes(&self) -> u32 {
        self.index_bytes() + self.max_vertices * self.vertex_stride_bytes()
    }

    /// Stride in bytes of one per-primitive record.
    pub fn prim_stride_bytes(&self) -> u32 {
        self.prim_dwords * 4
    }

    /// Total bytes occupied by one threadgroup in the intermediate buffer.
    pub fn group_bytes(&self) -> u32 {
        self.prim_offset_bytes() + self.max_primitives * self.prim_stride_bytes()
    }

    pub fn position_guard_layout(&self) -> Option<(u32, u32)> {
        let pos = self
            .vertex_outputs
            .iter()
            .find(|o| o.kind == 3 && o.cols == 4 && o.comp == 9)?;
        (pos.dword_offset.checked_add(4)? <= self.vertex_dwords).then(|| {
            (
                self.vertex_stride_bytes(),
                self.vertex_offset_bytes() + pos.dword_offset * 4,
            )
        })
    }

    pub fn fast_group_bytes(&self) -> u32 {
        compact_mesh_group_bytes(self.max_primitives, self.prim_dwords)
    }
}

pub(super) fn compact_mesh_group_bytes(max_primitives: u32, prim_dwords: u32) -> u32 {
    max_primitives * (1 + prim_dwords) * 4
}

#[derive(Clone, Copy)]
pub(super) enum OutputSource {
    Vertex {
        dword_offset: u32,
        avail_cols: u8,
    },
    Prim {
        dword_offset: u32,
        avail_cols: u8,
    },
    Zero,
    Weights,
    Corner {
        k: u32,
        dword_offset: u32,
        avail_cols: u8,
    },
}

pub(super) struct UnpackOutput {
    pub(super) sig: SigElement,
    pub(super) src: OutputSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LoadBase {
    Vertex,
    Prim,
    Corner(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AttributeLoad {
    base: LoadBase,
    float: bool,
    offset: u32,
    cols: u8,
}

// Four adjacent words of every vertex form one plane. A short final
// plane has no padding, so group sizes and indirect capacities stay fixed.
#[derive(Clone, Copy)]
pub(super) struct VertexPlanes {
    vertices: u32,
    tiled: bool,
    words: u32,
    start: u32,
}

impl VertexPlanes {
    pub(super) fn requested(vertices: u32, words: u32, start: u32) -> Option<Self> {
        let mode = std::env::var_os("VICTORY_MESH_VERTEX_PLANES")?;
        (words >= 16
            && (mode == "1" || mode == "64")
            && !mesh_position_guard_enabled()
            && !std::env::var_os("VICTORY_MESH_EMU_CLEAR").is_some_and(|v| v == "1"))
        .then(|| Self::new(vertices, words, start, mode == "64"))
    }

    fn new(vertices: u32, words: u32, start: u32, split: bool) -> Self {
        // The RX 5700 trials showed regressions with three-word tails.
        let tiled = split && vertices == 128 && words >= 24 && words % 4 != 3;
        Self {
            vertices: if tiled { 64 } else { vertices },
            tiled,
            words,
            start,
        }
    }

    fn layout(self, slot: u32) -> (u32, u32) {
        let first = slot & !3;
        let stride = (self.words - first).min(4);
        (
            self.start + 4 * (first * self.vertices + slot % 4),
            stride * 4,
        )
    }

    pub(super) fn address(self, s: &mut Shader, block: usize, group: V, vertex: V, slot: u32) -> V {
        let (offset, stride) = self.layout(slot);
        // Keep the high vertex bits as the first vertex of the tile.
        // Both producers and consumers share this byte address calculation.
        let (group, vertex) = if self.tiled {
            let mask = s.m.i32(63);
            let local = s.m.bin(block, Bin::And, vertex, mask);
            let high = s.m.i32(!63u32);
            let first = s.m.bin(block, Bin::And, vertex, high);
            let width = s.m.i32(self.words * 4);
            let delta = s.m.bin(block, Bin::Mul, first, width);
            (s.m.bin(block, Bin::Add, group, delta), local)
        } else {
            (group, vertex)
        };
        let pitch = s.m.i32(stride);
        let rel = s.m.bin(block, Bin::Mul, vertex, pitch);
        let base = s.m.bin(block, Bin::Add, group, rel);
        let offset = s.m.i32(offset);
        s.m.bin(block, Bin::Add, base, offset)
    }
}

fn attribute_loads(plan: &[UnpackOutput]) -> (Vec<AttributeLoad>, Vec<Option<(usize, u8)>>) {
    plan_loads(plan, false)
}

fn plan_loads(
    plan: &[UnpackOutput],
    planes: bool,
) -> (Vec<AttributeLoad>, Vec<Option<(usize, u8)>>) {
    let mut requests = Vec::new();
    for (id, out) in plan.iter().enumerate() {
        let (base, offset, avail) = match out.src {
            OutputSource::Vertex {
                dword_offset,
                avail_cols,
            } => (LoadBase::Vertex, dword_offset, avail_cols),
            OutputSource::Prim {
                dword_offset,
                avail_cols,
            } => (LoadBase::Prim, dword_offset, avail_cols),
            OutputSource::Corner {
                k,
                dword_offset,
                avail_cols,
            } => (LoadBase::Corner(k), dword_offset, avail_cols),
            _ => continue,
        };
        let cols = out.sig.cols.min(avail).min(4);
        if cols > 0 {
            requests.push((base, out.sig.comp == 9, offset, cols, id));
        }
    }
    requests.sort_unstable();
    let mut loads: Vec<AttributeLoad> = Vec::new();
    let mut selected = vec![None; plan.len()];
    let mut pending = requests.as_slice();
    while let Some(&(base, float, start, _, _)) = pending.first() {
        let first = loads.len();
        let mut end = u64::from(start);
        let mut count = 0;
        for &(source, ty, offset, cols, id) in pending {
            if source != base || ty != float || u64::from(offset) > end {
                break;
            }
            end = end.max(u64::from(offset) + u64::from(cols));
            count += 1;
            if loads.len() > first
                && let Some(last) = loads.last_mut()
                && offset - last.offset <= u32::from(4 - cols)
            {
                let channel = (offset - last.offset) as u8;
                last.cols = last.cols.max(channel + cols);
                selected[id] = Some((loads.len() - 1, channel));
            } else {
                selected[id] = Some((loads.len(), 0));
                loads.push(AttributeLoad {
                    base,
                    float,
                    offset,
                    cols,
                });
            }
        }
        let (span, rest) = pending.split_at(count);
        pending = rest;
        let planar = planes && base != LoadBase::Prim;
        let start = if planar { start & !3 } else { start };
        // Planar reads must stop at each four-word boundary. Otherwise
        // only split attributes across loads when it saves a read, e.g.
        // four adjacent float3s can be served by three four-word reads.
        if !planar && (end - u64::from(start)).div_ceil(4) >= (loads.len() - first) as u64 {
            continue;
        }
        loads.truncate(first);
        for &(_, _, offset, _, id) in span {
            let relative = offset - start;
            selected[id] = Some((first + (relative / 4) as usize, (relative % 4) as u8));
        }
        for offset in (u64::from(start)..end).step_by(4) {
            loads.push(AttributeLoad {
                base,
                float,
                offset: offset as u32,
                cols: (end - offset).min(4) as u8,
            });
        }
    }
    (loads, selected)
}

fn attribute_channel((index, first): (usize, u8), col: u8) -> (usize, u32) {
    let lane = first + col;
    (index + usize::from(lane / 4), u32::from(lane % 4))
}

/// Generates a `vs_6_6` DXIL container that unpacks `emu`'s raw buffer (`t0,
/// space 3`) by `SV_VertexID` into the input signature expected by `ps_dxil`
/// (or rasterizer system values only for depth-only pipelines).
pub fn mesh_position_guard_enabled() -> bool {
    match std::env::var("VICTORY_MESH_EMU_GUARD_POS")
        .ok()
        .as_deref()
        .map(str::trim)
    {
        Some("0") => false,
        Some("1") => true,
        _ => super::lower::host_is_amd() && !super::on_wine(),
    }
}

pub fn unpack_vertex_shader(emu: &MeshEmu, ps_dxil: Option<&[u8]>) -> Result<Vec<u8>, ShaderError> {
    unpack_vertex_shader_mode(emu, ps_dxil, false)
}

pub fn unpack_vertex_shader_indexed(
    emu: &MeshEmu,
    ps_dxil: Option<&[u8]>,
) -> Result<Vec<u8>, ShaderError> {
    unpack_vertex_shader_mode(emu, ps_dxil, true)
}

// In each ten-bit field, a power-of-two limit leaves only the high
// index bits to check. The compute pass may also treat bit 9 as an index.
pub(super) fn packed_invalid_mask(max_vertices: u32, index_mask: u32) -> Option<u32> {
    if !max_vertices.is_power_of_two() || max_vertices > 512 {
        return None;
    }
    let lane = index_mask & !(max_vertices - 1);
    Some(0x8000_0000 | lane | (lane << 10) | (lane << 20))
}

fn unpack_vertex_shader_mode(
    emu: &MeshEmu,
    ps_dxil: Option<&[u8]>,
    indexed: bool,
) -> Result<Vec<u8>, ShaderError> {
    if emu.max_vertices == 0 || emu.max_primitives == 0 {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "an empty mesh shader output",
        });
    }

    let plan = build_output_plan(emu, ps_dxil)?;
    if indexed
        && (!indexed_unpack_plan(&plan)
            || (mesh_position_guard_enabled() && emu.position_guard_layout().is_none()))
    {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "indexed unpack requires vertex-only raster outputs and a valid position layout",
        });
    }

    let mut s = Shader::new(false);
    s.inputs = vec![SigElement {
        name: "SV_VertexID".into(),
        index: 0,
        kind: 1,
        comp: 5,
        interp: 0,
        row: Some(0),
        col: 0,
        cols: 1,
        usage: 1,
        half: false,
    }];
    s.outputs = plan.iter().map(|o| o.sig.clone()).collect();
    if plan.iter().any(|o| {
        o.sig.kind == 0
            && (o.sig.name == super::lower::EMULATED_BARYCENTRICS
                || o.sig.name.starts_with(super::lower::EMULATED_CORNER))
    }) {
        super::bary_gs::validate_raster_signature(&s.outputs)?;
    }

    let buf = s.emu_srv_handle();
    let e = s.entry;
    let i32t = s.t.i32;
    let undef_i32 = s.m.undef(i32t);
    let vid = {
        let zero = s.m.i32(0);
        let z8 = s.m.i8(0);
        s.op(
            e,
            "loadInput.i32",
            Attr::ReadNone,
            i32t,
            4,
            &[zero, zero, z8, undef_i32],
        )
    };

    let int_ret = s.m.named_struct("dx.types.ResRet.i32", vec![i32t; 5]);
    let zero_i = s.m.i32(0);
    let (group_base, prim_idx, corner, packed, culled, indices, indexed_vertex) = if indexed {
        let one = s.m.i32(1);
        let adjusted = s.m.bin(e, Bin::Sub, vid, one);
        let mv = s.m.i32(emu.max_vertices);
        let group = s.m.bin(e, Bin::UDiv, adjusted, mv);
        let local = s.m.bin(e, Bin::URem, adjusted, mv);
        let stride = s.m.i32(emu.group_bytes());
        let base = s.m.bin(e, Bin::Mul, group, stride);
        let culled = s.m.cmp(e, pred::EQ, vid, zero_i);
        (
            base,
            zero_i,
            zero_i,
            zero_i,
            culled,
            Vec::new(),
            Some(local),
        )
    } else {
        let k3 = s.m.i32(3);
        let tri = s.m.bin(e, Bin::UDiv, vid, k3);
        let corner = s.m.bin(e, Bin::URem, vid, k3);
        let (group_idx, prim_idx) = if emu.max_primitives == 1 {
            (tri, s.m.i32(0))
        } else {
            let mp = s.m.i32(emu.max_primitives);
            (
                s.m.bin(e, Bin::UDiv, tri, mp),
                s.m.bin(e, Bin::URem, tri, mp),
            )
        };

        let group_stride = s.m.i32(emu.group_bytes());
        let group_base = s.m.bin(e, Bin::Mul, group_idx, group_stride);
        let k2 = s.m.i32(2);
        let prim_byte = s.m.bin(e, Bin::Shl, prim_idx, k2);
        let idx_off = s.m.bin(e, Bin::Add, group_base, prim_byte);

        let idx_load = {
            let mask1 = s.m.i8(1);
            let align4 = s.m.i32(4);
            s.op(
                e,
                "rawBufferLoad.i32",
                Attr::ReadOnly,
                int_ret,
                139,
                &[buf, idx_off, undef_i32, mask1, align4],
            )
        };
        let packed = s.m.extract(e, idx_load, 0);
        let invalid_mask = packed_invalid_mask(emu.max_vertices, 0x1ff);
        let mut culled = if let Some(bits) = invalid_mask {
            let bits = s.m.i32(bits);
            let invalid = s.m.bin(e, Bin::And, packed, bits);
            s.m.cmp(e, pred::NE, invalid, zero_i)
        } else {
            s.m.cmp(e, pred::SLT, packed, zero_i)
        };
        let mask = s.m.i32(0x1ff);
        let max_vertices = s.m.i32(emu.max_vertices);
        let mut indices = Vec::with_capacity(3);
        for k in 0..3 {
            let shift = s.m.i32(k * 10);
            let bits = s.m.bin(e, Bin::LShr, packed, shift);
            let idx = s.m.bin(e, Bin::And, bits, mask);
            if invalid_mask.is_none() {
                let past = s.m.cmp(e, pred::IUGE, idx, max_vertices);
                culled = s.m.bin(e, Bin::Or, culled, past);
            }
            indices.push(idx);
        }

        (group_base, prim_idx, corner, packed, culled, indices, None)
    };
    let guard_pos = (!indexed && mesh_position_guard_enabled())
        .then(|| {
            emu.vertex_outputs
                .iter()
                .find(|o| o.kind == 3 && o.cols == 4)
        })
        .flatten();
    let guard_bb = guard_pos.map(|_| s.m.new_block());
    let cull_bb = s.m.new_block();
    let draw_bb = s.m.new_block();
    if let (Some(pos), Some(guard_bb)) = (guard_pos, guard_bb) {
        s.m.terminate(e, Term::CondBr(culled, cull_bb, guard_bb));
        let mut bad_position = None;
        let stride = s.m.i32(emu.vertex_stride_bytes());
        let offset = s.m.i32(emu.vertex_offset_bytes() + pos.dword_offset * 4);
        let mask4 = s.m.i8(15);
        let align4 = s.m.i32(4);
        let exp_mask = s.m.i32(0x7f80_0000);
        for &idx in &indices {
            let rel = s.m.bin(guard_bb, Bin::Mul, idx, stride);
            let base = s.m.bin(guard_bb, Bin::Add, group_base, rel);
            let addr = s.m.bin(guard_bb, Bin::Add, base, offset);
            let load = s.op(
                guard_bb,
                "rawBufferLoad.i32",
                Attr::ReadOnly,
                int_ret,
                139,
                &[buf, addr, undef_i32, mask4, align4],
            );
            for channel in 0..4 {
                let bits = s.m.extract(guard_bb, load, channel);
                let exp = s.m.bin(guard_bb, Bin::And, bits, exp_mask);
                let bad = s.m.cmp(guard_bb, pred::EQ, exp, exp_mask);
                bad_position = Some(match bad_position {
                    Some(prev) => s.m.bin(guard_bb, Bin::Or, prev, bad),
                    None => bad,
                });
            }
        }
        s.m.terminate(
            guard_bb,
            Term::CondBr(bad_position.unwrap(), cull_bb, draw_bb),
        );
    } else {
        s.m.terminate(e, Term::CondBr(culled, cull_bb, draw_bb));
    }

    // Culled primitive: write a finite, identical off-screen degenerate position
    // (-2, -2, -2, 1) to SV_Position so every corner lies strictly outside the
    // clip frustum (x < -w, y < -w, z < 0) with zero screen area. This avoids
    // NaN rasterizer hangs observed on AMD RDNA 1 (RX 5700 XT) while remaining
    // guaranteed-culled regardless of DepthClipEnable.
    let neg_two_f = s.m.f32((-2.0f32).to_bits());
    let one_f = s.m.f32(1.0f32.to_bits());
    let zero_f_cull = s.m.f32(0);
    for (id, out) in plan.iter().enumerate() {
        for c in 0..out.sig.cols {
            let (suffix, val) = if out.sig.kind == 3 {
                (".f32", if c == 3 { one_f } else { neg_two_f })
            } else if out.sig.comp == 9 {
                (".f32", zero_f_cull)
            } else {
                (".i32", zero_i)
            };
            let id_k = s.m.i32(id as u32);
            let col_k = s.m.i8(c);
            s.op(
                cull_bb,
                &format!("storeOutput{suffix}"),
                Attr::NoUnwind,
                s.t.void,
                5,
                &[id_k, zero_i, col_k, val],
            );
        }
    }
    s.m.terminate(cull_bb, Term::Ret);

    // Active primitive: load vertex and/or per-primitive attributes and store them.
    let needs_vert = plan
        .iter()
        .any(|o| matches!(o.src, OutputSource::Vertex { .. }));
    let needs_prim = plan
        .iter()
        .any(|o| matches!(o.src, OutputSource::Prim { .. }));

    let planes = VertexPlanes::requested(emu.max_vertices, emu.vertex_dwords, emu.index_bytes());
    let vertex = if needs_vert {
        let v_idx = if let Some(local) = indexed_vertex {
            local
        } else {
            let k10 = s.m.i32(10);
            let shift = s.m.bin(draw_bb, Bin::Mul, corner, k10);
            let shifted = s.m.bin(draw_bb, Bin::LShr, packed, shift);
            let mask = s.m.i32(0x1FF);
            s.m.bin(draw_bb, Bin::And, shifted, mask)
        };
        Some(v_idx)
    } else {
        None
    };
    let v_base = vertex.filter(|_| planes.is_none()).map(|v_idx| {
        let v_stride = s.m.i32(emu.vertex_stride_bytes());
        let v_rel = s.m.bin(draw_bb, Bin::Mul, v_idx, v_stride);
        let v_off_base = s.m.i32(emu.vertex_offset_bytes());
        let v_off = s.m.bin(draw_bb, Bin::Add, v_off_base, v_rel);
        s.m.bin(draw_bb, Bin::Add, group_base, v_off)
    });

    let p_base = if needs_prim {
        let p_stride = s.m.i32(emu.prim_stride_bytes());
        let p_rel = s.m.bin(draw_bb, Bin::Mul, prim_idx, p_stride);
        let p_off_base = s.m.i32(emu.prim_offset_bytes());
        let p_off = s.m.bin(draw_bb, Bin::Add, p_off_base, p_rel);
        Some(s.m.bin(draw_bb, Bin::Add, group_base, p_off))
    } else {
        None
    };

    let mut corners = [None; 3];
    for k in 0..3 {
        if planes.is_some()
            || !plan
                .iter()
                .any(|o| matches!(o.src, OutputSource::Corner { k: c, .. } if c == k))
        {
            continue;
        }
        let stride = s.m.i32(emu.vertex_stride_bytes());
        let rel = s.m.bin(draw_bb, Bin::Mul, indices[k as usize], stride);
        let offset = s.m.i32(emu.vertex_offset_bytes());
        let off = s.m.bin(draw_bb, Bin::Add, offset, rel);
        corners[k as usize] = Some(s.m.bin(draw_bb, Bin::Add, group_base, off));
    }
    let zero_f = s.m.f32(0);
    let align4 = s.m.i32(4);
    let (loads, selected) = plan_loads(&plan, planes.is_some());
    if planes.is_some()
        && loads.iter().any(|load| {
            load.base != LoadBase::Prim
                && load
                    .offset
                    .checked_add(u32::from(load.cols))
                    .is_none_or(|end| end > emu.vertex_dwords)
        })
    {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "mesh plane load exceeds the vertex record",
        });
    }
    let mut loaded = vec![None; loads.len()];
    for (id, out) in plan.iter().enumerate() {
        if let OutputSource::Weights = out.src {
            for c in 0..out.sig.cols {
                let ck = s.m.i32(u32::from(c));
                let x = s.m.bin(draw_bb, Bin::Xor, corner, ck);
                let one = s.m.i32(1);
                let w = s.m.bin(draw_bb, Bin::LShr, one, x);
                let f = s.m.cast(draw_bb, Cast::UiToFp, w, s.t.f32);
                let id_k = s.m.i32(id as u32);
                let col_k = s.m.i8(c);
                s.op(
                    draw_bb,
                    "storeOutput.f32",
                    Attr::NoUnwind,
                    s.t.void,
                    5,
                    &[id_k, zero_i, col_k, f],
                );
            }
            continue;
        }
        let avail = match out.src {
            OutputSource::Vertex { avail_cols, .. }
            | OutputSource::Prim { avail_cols, .. }
            | OutputSource::Corner { avail_cols, .. } => avail_cols,
            _ => 0,
        };
        let load_cols = out.sig.cols.min(avail).min(4);
        for c in 0..out.sig.cols {
            let suffix = if out.sig.comp == 9 { ".f32" } else { ".i32" };
            let val = match selected[id] {
                Some(first) if c < load_cols => {
                    let (index, channel) = attribute_channel(first, c);
                    let value = *loaded[index].get_or_insert_with(|| {
                        let load = loads[index];
                        let addr = match (planes, load.base) {
                            (Some(layout), LoadBase::Vertex) => layout.address(
                                &mut s,
                                draw_bb,
                                group_base,
                                vertex.unwrap(),
                                load.offset,
                            ),
                            (Some(layout), LoadBase::Corner(k)) => layout.address(
                                &mut s,
                                draw_bb,
                                group_base,
                                indices[k as usize],
                                load.offset,
                            ),
                            _ => {
                                let base = match load.base {
                                    LoadBase::Vertex => v_base.expect("vertex base"),
                                    LoadBase::Prim => p_base.expect("prim base"),
                                    LoadBase::Corner(k) => {
                                        corners[k as usize].expect("corner base")
                                    }
                                };
                                if load.offset == 0 {
                                    base
                                } else {
                                    let disp = s.m.i32(load.offset * 4);
                                    s.m.bin(draw_bb, Bin::Add, base, disp)
                                }
                            }
                        };
                        let mask = s.m.i8((1u8 << load.cols) - 1);
                        s.op(
                            draw_bb,
                            if load.float {
                                "rawBufferLoad.f32"
                            } else {
                                "rawBufferLoad.i32"
                            },
                            Attr::ReadOnly,
                            if load.float { s.t.res_ret } else { int_ret },
                            139,
                            &[buf, addr, undef_i32, mask, align4],
                        )
                    });
                    s.m.extract(draw_bb, value, channel)
                }
                _ if out.sig.comp == 9 => zero_f,
                _ => zero_i,
            };
            let id_k = s.m.i32(id as u32);
            let col_k = s.m.i8(c);
            s.op(
                draw_bb,
                &format!("storeOutput{suffix}"),
                Attr::NoUnwind,
                s.t.void,
                5,
                &[id_k, zero_i, col_k, val],
            );
        }
    }
    s.m.terminate(draw_bb, Term::Ret);
    Ok(s.finish())
}

fn indexed_unpack_plan(plan: &[UnpackOutput]) -> bool {
    plan.iter().all(|o| {
        matches!(o.sig.kind, 0 | 3)
            && matches!(o.src, OutputSource::Vertex { .. } | OutputSource::Zero)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MeshOutputMask {
    pub(super) vertex: Vec<bool>,
    pub(super) primitive: Vec<bool>,
    pub(super) packed_widths: Option<Vec<u8>>,
}

impl MeshOutputMask {
    pub(super) fn retains(&self, primitive: bool, slot: u32) -> bool {
        let slots = if primitive {
            &self.primitive
        } else {
            &self.vertex
        };
        slots.get(slot as usize).copied().unwrap_or(true)
    }
}

fn output_mask(emu: &MeshEmu, plan: &[UnpackOutput]) -> Result<MeshOutputMask, ShaderError> {
    let mut mask = MeshOutputMask {
        vertex: vec![false; emu.vertex_dwords as usize],
        primitive: vec![false; emu.prim_dwords as usize],
        packed_widths: None,
    };
    for load in attribute_loads(plan).0 {
        let slots = match load.base {
            LoadBase::Vertex | LoadBase::Corner(_) => &mut mask.vertex,
            LoadBase::Prim => &mut mask.primitive,
        };
        let start = load.offset as usize;
        let end = start + usize::from(load.cols);
        if let Some(used) = slots.get_mut(start..end) {
            used.fill(true);
        } else {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "mesh output mask exceeds the output record",
            });
        }
    }
    if mesh_position_guard_enabled() {
        let (stride, offset) = emu
            .position_guard_layout()
            .ok_or(ShaderError::Unsupported {
                offset: 0,
                what: "mesh position guard without valid layout",
            })?;
        let start = ((offset - emu.vertex_offset_bytes()) / 4) as usize;
        if stride == 0 || start + 4 > mask.vertex.len() {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "mesh position guard outside output mask",
            });
        }
        mask.vertex[start..start + 4].fill(true);
    }
    Ok(mask)
}

// Preserve each input's leading columns, even when only a later lane is read.
// Keep one word for unread semantics so row and name matching stay identical.
fn packed_prefixes(emu: &MeshEmu, mask: &mut MeshOutputMask) -> Option<MeshEmu> {
    if emu.prim_dwords != 0
        || !emu.prim_outputs.is_empty()
        || mask.vertex.len() != emu.vertex_dwords as usize
        || emu.position_guard_layout().is_none()
    {
        return None;
    }
    let mut packed = emu.clone();
    let mut original = 0;
    let mut next = 0;
    let mut widths = Vec::new();
    for out in &mut packed.vertex_outputs {
        if !matches!(out.kind, 0 | 3)
            || !(1..=4).contains(&out.cols)
            || out.dword_offset as usize != original
        {
            return None;
        }
        let end = original + usize::from(out.cols);
        let reads = mask.vertex.get(original..end)?;
        if out.kind == 0 {
            out.cols = reads.iter().rposition(|&used| used).unwrap_or(0) as u8 + 1;
        }
        out.dword_offset = next;
        next += u32::from(out.cols);
        original = end;
        widths.push(out.cols);
    }
    if original != mask.vertex.len() || next >= emu.vertex_dwords {
        return None;
    }
    packed.vertex_dwords = next;
    mask.packed_widths = Some(widths);
    Some(packed)
}

pub(super) fn linked_packing(emu: &MeshEmu, ps: &[u8]) -> Option<(MeshEmu, MeshOutputMask)> {
    let plan = build_output_plan(emu, Some(ps)).ok()?;
    let mut mask = output_mask(emu, &plan).ok()?;
    let packed = packed_prefixes(emu, &mut mask)?;
    let linked = build_output_plan(&packed, Some(ps)).ok()?;
    if plan.len() != linked.len() {
        return None;
    }
    for (old, new) in plan.iter().zip(&linked) {
        if old.sig != new.sig {
            return None;
        }
        match (old.src, new.src) {
            (OutputSource::Zero, OutputSource::Zero) => {}
            (
                OutputSource::Vertex {
                    dword_offset: a,
                    avail_cols: x,
                },
                OutputSource::Vertex {
                    dword_offset: b,
                    avail_cols: y,
                },
            ) => {
                let width = old.sig.cols.min(x);
                if width != new.sig.cols.min(y) {
                    return None;
                }
                if width == 0 {
                    continue;
                }
                let same =
                    emu.vertex_outputs
                        .iter()
                        .zip(&packed.vertex_outputs)
                        .any(|(src, dst)| {
                            a.checked_sub(src.dword_offset).is_some_and(|delta| {
                                delta + u32::from(width) <= u32::from(dst.cols)
                                    && b == dst.dword_offset + delta
                            })
                        });
                if !same {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some((packed, mask))
}

pub(super) fn depth_packed_layout(emu: &MeshEmu) -> Option<MeshEmu> {
    let mut positions = emu.vertex_outputs.iter().filter(|o| o.kind == 3);
    let mut position = positions.next()?.clone();
    if positions.next().is_some()
        || position.comp != 9
        || position.cols != 4
        || position.dword_offset.checked_add(4)? > emu.vertex_dwords
        || emu.vertex_outputs.iter().any(|o| !matches!(o.kind, 0 | 3))
        || emu.prim_outputs.iter().any(|o| o.kind != 0)
        || (emu.vertex_dwords == 4 && emu.prim_dwords == 0)
    {
        return None;
    }
    position.dword_offset = 0;
    Some(MeshEmu {
        vertex_dwords: 4,
        prim_dwords: 0,
        vertex_outputs: vec![position],
        prim_outputs: Vec::new(),
        ..emu.clone()
    })
}

pub(super) fn mesh_output_mask(
    emu: &MeshEmu,
    ps_dxil: Option<&[u8]>,
) -> Result<MeshOutputMask, ShaderError> {
    output_mask(emu, &build_output_plan(emu, ps_dxil)?)
}

pub(super) fn vertex_plan(
    emu: &MeshEmu,
    ps_dxil: Option<&[u8]>,
) -> Result<Vec<UnpackOutput>, ShaderError> {
    let plan = build_output_plan(emu, ps_dxil)?;
    if plan
        .iter()
        .any(|o| matches!(o.src, OutputSource::Corner { .. }))
    {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "mesh vertex mode: another corner's attribute",
        });
    }
    Ok(plan)
}

// Keep signature rows, interpolation and buffer offsets stable. Only the
// unread suffix can go: sparse reads still need the original channel indices.
fn trim_pixel_input(src: OutputSource, input: &SigElement) -> OutputSource {
    if input.kind != 0 || input.half || input.row.is_none() {
        return src;
    }
    let width = (u8::BITS - input.usage.leading_zeros()) as u8;
    match src {
        OutputSource::Vertex {
            dword_offset,
            avail_cols,
        } => OutputSource::Vertex {
            dword_offset,
            avail_cols: avail_cols.min(width),
        },
        OutputSource::Prim {
            dword_offset,
            avail_cols,
        } => OutputSource::Prim {
            dword_offset,
            avail_cols: avail_cols.min(width),
        },
        _ => src,
    }
}

fn build_output_plan(
    emu: &MeshEmu,
    ps_dxil: Option<&[u8]>,
) -> Result<Vec<UnpackOutput>, ShaderError> {
    let mut plan = Vec::new();
    let mut occupied: BTreeMap<u32, u8> = BTreeMap::new();
    let mut next_row: u32 = 0;

    fn occupy(occupied: &mut BTreeMap<u32, u8>, next_row: &mut u32, row: u32, col: u8, cols: u8) {
        let mask = ((1u8 << cols.min(4)) - 1) << col.min(3);
        *occupied.entry(row).or_default() |= mask;
        *next_row = (*next_row).max(row + 1);
    }

    let mut emitted_sys: Vec<(u8, u32)> = Vec::new();

    if let Some(ps_bytes) = ps_dxil {
        let c = Container::parse(ps_bytes)?;
        let trim = super::lower::host_is_amd()
            && std::env::var_os("VICTORY_MESH_PIXEL_READS").is_some_and(|v| v == "1");
        let ps_inputs = match c.part(FourCC::ISG1) {
            Some(part) => super::parse_signature(part.data, trim)?,
            None => Vec::new(),
        };
        let ps_interps = c
            .part(FourCC::PSV0)
            .map(|p| psv_input_interps(p.data))
            .unwrap_or_default();

        for pi in &ps_inputs {
            if !matches!(pi.kind, 0 | 3 | 4 | 5 | 6 | 7) {
                continue;
            }
            if pi.kind == 0 && pi.row.is_some() {
                let corner = pi
                    .name
                    .strip_prefix(super::lower::EMULATED_CORNER)
                    .and_then(|rest| {
                        let (k, name) = rest.split_once('_')?;
                        let k: u32 = k.parse().ok().filter(|k| (0..=2).contains(k))?;
                        Some((
                            k,
                            SigElement {
                                name: name.into(),
                                ..pi.clone()
                            },
                        ))
                    });
                let src = if pi.name == super::lower::EMULATED_BARYCENTRICS {
                    Some(OutputSource::Weights)
                } else if let Some((k, of)) = corner {
                    let original = ps_inputs
                        .iter()
                        .find(|p| {
                            p.kind == 0
                                && p.name.eq_ignore_ascii_case(&of.name)
                                && p.index == of.index
                                && p.col == of.col
                                && p.cols == of.cols
                        })
                        .unwrap_or(&of);
                    let Some((o, primitive, semantic)) = find_mesh_output(emu, original) else {
                        return Err(ShaderError::Unsupported {
                            offset: 0,
                            what: "mesh barycentric corner without an output",
                        });
                    };
                    if !semantic && !o.name.eq_ignore_ascii_case(&of.name) {
                        return Err(ShaderError::Unsupported {
                            offset: 0,
                            what: "ambiguous mesh barycentric corner",
                        });
                    }
                    let skip = if semantic {
                        0
                    } else {
                        u32::from(original.col - o.col)
                    };
                    let avail_cols = o.cols - skip as u8;
                    let dword_offset = o.dword_offset + skip;
                    Some(if primitive {
                        OutputSource::Prim {
                            dword_offset,
                            avail_cols,
                        }
                    } else {
                        OutputSource::Corner {
                            k,
                            dword_offset,
                            avail_cols,
                        }
                    })
                } else {
                    None
                };
                if let Some(src) = src {
                    let row = pi.row.unwrap_or(next_row);
                    let interp = match src {
                        OutputSource::Weights => ps_interps
                            .iter()
                            .find(|&&(r, c, k, _)| r == row && c == pi.col && k == pi.kind)
                            .map_or(pi.interp.max(2), |&(_, _, _, m)| m),
                        _ => 1,
                    };
                    occupy(&mut occupied, &mut next_row, row, pi.col, pi.cols);
                    plan.push(UnpackOutput {
                        sig: SigElement {
                            name: pi.name.clone(),
                            index: pi.index,
                            kind: 0,
                            comp: pi.comp,
                            interp,
                            row: Some(row),
                            col: pi.col,
                            cols: pi.cols,
                            usage: (1u8 << pi.cols) - 1,
                            half: false,
                        },
                        src,
                    });
                    continue;
                }
            }
            let (found, from_prim, semantic_match) = find_mesh_output(emu, pi)
                .map_or((None, false, false), |(output, primitive, semantic)| {
                    (Some(output), primitive, semantic)
                });
            let row = pi.row.unwrap_or(next_row);
            let (col, cols) = if pi.kind == 3 {
                (0, 4)
            } else {
                (pi.col, pi.cols)
            };
            let src = match found {
                Some(o) if pi.kind == 3 && !from_prim => OutputSource::Vertex {
                    dword_offset: o.dword_offset,
                    avail_cols: o.cols,
                },
                Some(o) if semantic_match || (col >= o.col && (col - o.col) < o.cols) => {
                    let skip = if semantic_match {
                        0
                    } else {
                        u32::from(col - o.col)
                    };
                    let avail_cols = o.cols - skip as u8;
                    let dword_offset = o.dword_offset + skip;
                    if from_prim {
                        OutputSource::Prim {
                            dword_offset,
                            avail_cols,
                        }
                    } else {
                        OutputSource::Vertex {
                            dword_offset,
                            avail_cols,
                        }
                    }
                }
                _ => OutputSource::Zero,
            };

            let src = if trim { trim_pixel_input(src, pi) } else { src };
            let ps_interp = ps_interps
                .iter()
                .find(|&&(r, c, k, _)| r == row && c == pi.col && k == pi.kind)
                .map(|&(_, _, _, m)| m)
                .unwrap_or(0);
            let interp = match pi.kind {
                3 => 4,
                4 | 5 => 1,
                6 | 7 => 2,
                _ => match ps_interp {
                    1 => 1,
                    2 | 3 | 6 => 2,
                    4 | 5 | 7 => 4,
                    _ if from_prim => 1,
                    _ if pi.comp == 9 => 2,
                    _ => 1,
                },
            };

            if pi.kind != 0 {
                emitted_sys.push((pi.kind, pi.index));
            }
            occupy(&mut occupied, &mut next_row, row, col, cols);
            plan.push(UnpackOutput {
                sig: SigElement {
                    name: pi.name.clone(),
                    index: pi.index,
                    kind: pi.kind,
                    comp: pi.comp,
                    interp,
                    row: Some(row),
                    col,
                    cols,
                    usage: (1u8 << cols) - 1,
                    half: false,
                },
                src,
            });
        }
    }

    for (outputs, from_prim) in [(&emu.vertex_outputs, false), (&emu.prim_outputs, true)] {
        for o in outputs {
            if !matches!(o.kind, 3..=7) {
                continue;
            }
            if emitted_sys.contains(&(o.kind, o.index)) {
                continue;
            }
            emitted_sys.push((o.kind, o.index));
            let mask = ((1u8 << o.cols.min(4)) - 1) << o.col.min(3);
            let (row, col) = match o.row {
                Some(r) if (occupied.get(&r).copied().unwrap_or(0) & mask) == 0 => (r, o.col),
                _ if next_row < 32 => (next_row, 0),
                _ => (
                    (0..32)
                        .find(|r| occupied.get(r).copied().unwrap_or(0) == 0)
                        .unwrap_or(next_row),
                    0,
                ),
            };
            occupy(&mut occupied, &mut next_row, row, col, o.cols);
            let interp = match o.kind {
                3 => 4,
                4 | 5 => 1,
                _ if from_prim => 1,
                _ => 2,
            };
            let src = if from_prim {
                OutputSource::Prim {
                    dword_offset: o.dword_offset,
                    avail_cols: o.cols,
                }
            } else {
                OutputSource::Vertex {
                    dword_offset: o.dword_offset,
                    avail_cols: o.cols,
                }
            };
            plan.push(UnpackOutput {
                sig: SigElement {
                    name: o.name.clone(),
                    index: o.index,
                    kind: o.kind,
                    comp: o.comp,
                    interp,
                    row: Some(row),
                    col,
                    cols: o.cols,
                    usage: (1u8 << o.cols) - 1,
                    half: false,
                },
                src,
            });
        }
    }

    if !plan
        .iter()
        .any(|o| o.sig.kind == 3 && matches!(o.src, OutputSource::Vertex { avail_cols: 4, .. }))
    {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "mesh emulation without a complete vertex position",
        });
    }

    Ok(plan)
}

fn find_mesh_output<'a>(emu: &'a MeshEmu, pi: &SigElement) -> Option<(&'a MeshOutput, bool, bool)> {
    let candidates = || {
        emu.vertex_outputs
            .iter()
            .map(|o| (o, false))
            .chain(emu.prim_outputs.iter().map(|o| (o, true)))
    };
    let by_semantic = |o: &MeshOutput| {
        o.kind == pi.kind
            && o.index == pi.index
            && (pi.kind != 0 || o.name.eq_ignore_ascii_case(&pi.name))
    };
    let by_row = |o: &MeshOutput| {
        pi.row.is_some() && o.row == pi.row && pi.col >= o.col && pi.col < o.col + o.cols
    };
    let mut matches = candidates().filter(|(o, _)| by_semantic(o));
    if let Some((first, primitive)) = matches.next() {
        if matches.next().is_none() {
            return Some((first, primitive, true));
        }
        let mut same_row = candidates().filter(|(o, _)| by_semantic(o) && by_row(o));
        let (output, primitive) = same_row.next()?;
        return same_row
            .next()
            .is_none()
            .then_some((output, primitive, false));
    }
    if pi.kind != 0 {
        return None;
    }
    let mut positions = candidates().filter(|(o, _)| o.kind == 0 && by_row(o));
    let (output, primitive) = positions.next()?;
    positions
        .next()
        .is_none()
        .then_some((output, primitive, false))
}

pub(super) fn psv_input_interps(psv: &[u8]) -> Vec<(u32, u8, u8, u8)> {
    fn take_u32(data: &[u8], off: &mut usize) -> Option<usize> {
        let n = u32_at(data, *off).ok()? as usize;
        *off = off.checked_add(4)?;
        Some(n)
    }
    fn parse(data: &[u8]) -> Option<Vec<(u32, u8, u8, u8)>> {
        let mut off = 0;
        let info_size = take_u32(data, &mut off)?;
        if info_size < 36 {
            return None;
        }
        let in_count = *data.get(off.checked_add(28)?)? as usize;
        off = off.checked_add(info_size)?;
        let res_count = take_u32(data, &mut off)?;
        if res_count != 0 {
            let res_size = take_u32(data, &mut off)?;
            off = off.checked_add(res_count.checked_mul(res_size)?)?;
        }
        let str_size = take_u32(data, &mut off)?;
        off = off.checked_add(str_size)?;
        let idx_count = take_u32(data, &mut off)?;
        off = off.checked_add(idx_count.checked_mul(4)?)?;
        if in_count == 0 {
            return Some(Vec::new());
        }
        let sig_size = take_u32(data, &mut off)?;
        if sig_size < 16 {
            return None;
        }
        let mut out = Vec::with_capacity(in_count);
        for i in 0..in_count {
            let start = off.checked_add(i.checked_mul(sig_size)?)?;
            let e = data.get(start..start.checked_add(sig_size)?)?;
            out.push((u32::from(e[9]), (e[10] >> 4) & 3, e[11], e[13]));
        }
        Some(out)
    }
    parse(psv).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulated_mesh_depth_quad_mask_uses_unpack_position() {
        let layout = sample_emu();
        let unpack = unpack_vertex_shader(&layout, None).expect("position-producing unpack VS");
        let mask = crate::emit::quad_mask_ps(&unpack).expect("quad mask pixel shader");
        assert!(!mask.dxil.is_empty());
        let linked = unpack_vertex_shader(&layout, Some(&mask.dxil)).expect("linked unpack VS");
        let linked_mask = crate::emit::quad_mask_ps(&linked).expect("linked position signature");
        assert!(!linked_mask.dxil.is_empty());
    }

    fn sample_emu() -> MeshEmu {
        MeshEmu {
            threads: 64,
            max_vertices: 64,
            max_primitives: 64,
            vertex_dwords: 4,
            prim_dwords: 0,
            reads_group_id: false,
            vertex_outputs: vec![MeshOutput {
                name: "SV_Position".into(),
                index: 0,
                kind: 3,
                comp: 9,
                interp: 4,
                row: Some(0),
                col: 0,
                cols: 4,
                dword_offset: 0,
            }],
            prim_outputs: Vec::new(),
        }
    }

    fn fixture_fast_mesh<F>(
        lds_bytes: u32,
        body: &[u32],
        f: F,
    ) -> Result<super::super::HostShader, ShaderError>
    where
        F: FnOnce(
            &crate::dxbc::Container<'_>,
            &crate::native::NativeProgram,
            &crate::ir::Program,
            &crate::structure::Structured,
            &crate::io::Io,
            &crate::resource::Resources,
        ) -> Result<super::super::HostShader, ShaderError>,
    {
        fixture_mesh_with_varying(lds_bytes, body, false, f)
    }

    fn fixture_mesh_with_varying<F>(
        lds_bytes: u32,
        body: &[u32],
        extra: bool,
        f: F,
    ) -> Result<super::super::HostShader, ShaderError>
    where
        F: FnOnce(
            &crate::dxbc::Container<'_>,
            &crate::native::NativeProgram,
            &crate::ir::Program,
            &crate::structure::Structured,
            &crate::io::Io,
            &crate::resource::Resources,
        ) -> Result<super::super::HostShader, ShaderError>,
    {
        use crate::native::{HwStage, MeshIo, NativeProgram, StageIo};
        let mut words = Vec::new();
        for (reg, value) in [0u32, 0, 0, 1.0f32.to_bits(), 0x0020_0400]
            .into_iter()
            .enumerate()
        {
            words.extend([0x7e00_02ff | (reg as u32) << 17, value]);
        }
        words.extend_from_slice(body);
        words.extend([0xf800_00cf, 0x0302_0100, 0xf800_0941, 4, 0xbf81_0000]);
        let native = NativeProgram {
            stage: HwStage::Ms,
            wave64: false,
            vgprs: 8,
            layout: Vec::new(),
            used: Vec::new(),
            io: StageIo::Ms(MeshIo {
                outputs: Vec::new(),
                clip_cntl: 0,
                threads: 32,
                max_vertices: 3,
                max_primitives: 1,
                topology: 2,
                lds_bytes,
            }),
            code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
        };
        let mut outputs = vec![SigElement {
            name: "SV_Position".into(),
            index: 0,
            kind: 3,
            comp: 9,
            interp: 4,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        }];
        if extra {
            outputs.insert(
                0,
                SigElement {
                    name: "TEXCOORD".into(),
                    index: 0,
                    kind: 0,
                    comp: 9,
                    interp: 2,
                    row: Some(1),
                    col: 0,
                    cols: 4,
                    usage: 15,
                    half: false,
                },
            );
        }
        let sig = super::super::container::signature(&outputs, false);
        let c = crate::dxbc::Container {
            digest: [0; 16],
            version: (0, 0),
            size: 0,
            parts: vec![crate::dxbc::Part {
                fourcc: FourCC::OSG1,
                offset: 0,
                data: &sig,
            }],
            raw: &[],
        };
        let p = crate::ir::build(&native.code, native.wave64, native.vgprs).expect("ir");
        let st = crate::structure::structure(&p).expect("structure");
        let io = crate::io::raise(&p, &native).expect("io");
        let res =
            crate::resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resources");
        f(&c, &native, &p, &st, &io, &res)
    }

    #[test]
    fn fast_mesh_fixture_emits_index_and_vertex_shaders() {
        use super::super::{emit, lower};
        let cs =
            lower::with_mesh_index_only(|| fixture_fast_mesh(0, &[], emit)).expect("index compute");
        let emu = cs.mesh_emu.as_ref().expect("mesh layout");
        assert_eq!((emu.max_vertices, emu.max_primitives), (3, 1));
        let minimal = lower::with_mesh_vertex_indexed(|| {
            lower::with_mesh_index_only(|| fixture_fast_mesh(0, &[], emit))
        })
        .expect("only hardware indices");
        assert_eq!(minimal.mesh_emu.as_ref(), Some(emu));
        assert_eq!(emu.fast_group_bytes(), 4);
        assert!(!lower::mesh_fast_translation());
        for indexed in [false, true] {
            let plan = vertex_plan(emu, None).expect("plan");
            let vs = lower::with_mesh_vertex(plan, || {
                if indexed {
                    lower::with_mesh_vertex_indexed(|| fixture_fast_mesh(0, &[], emit))
                } else {
                    fixture_fast_mesh(0, &[], emit)
                }
            })
            .expect("vertex");
            let c = Container::parse(&vs.dxil).expect("DXIL");
            let ins = super::super::signature(c.part(FourCC::ISG1).unwrap().data).unwrap();
            assert_eq!(ins[0].name, "SV_VertexID");
            let out = super::super::signature(c.part(FourCC::OSG1).unwrap().data).unwrap();
            assert!(out.iter().any(|s| s.kind == 3 && s.cols == 4));
            assert_eq!(
                vs.mesh_emu.as_ref().unwrap().group_bytes(),
                emu.group_bytes()
            );
        }
        assert!(!lower::mesh_fast_translation());
    }

    #[test]
    fn fused_index_translation_keeps_vertex_layout_and_restores_scope() {
        use super::super::{emit, lower};
        let full = lower::with_mesh_output_mask(
            MeshOutputMask {
                vertex: vec![true; 4],
                primitive: vec![],
                packed_widths: None,
            },
            || fixture_fast_mesh(0, &[], emit),
        )
        .unwrap();
        let fused = lower::with_mesh_fused_index(|| fixture_fast_mesh(0, &[], emit)).unwrap();
        assert_eq!(full.mesh_emu, fused.mesh_emu);
        assert_ne!(full.dxil, fused.dxil);
        #[cfg(windows)]
        if let Ok(mut validator) = super::super::validator::Validator::load(
            super::super::validator::Validator::default_path().as_deref(),
        ) {
            let mut dxil = fused.dxil.clone();
            validator.validate(&mut dxil).expect("fused index DXIL");
        }
        assert!(!lower::mesh_fast_translation());
        let unwound =
            std::panic::catch_unwind(|| lower::with_mesh_fused_index(|| panic!("scope test")));
        assert!(unwound.is_err());
        assert!(!lower::mesh_fast_translation());
    }

    #[test]
    fn fast_mesh_refuses_shared_memory_and_restores_translation_scope() {
        use super::super::{emit, lower};
        let cs = lower::with_mesh_index_only(|| fixture_fast_mesh(0, &[], emit)).unwrap();
        let plan = vertex_plan(cs.mesh_emu.as_ref().unwrap(), None).unwrap();
        let rejected = lower::with_mesh_vertex(plan, || fixture_fast_mesh(256, &[], emit));
        assert!(rejected.is_err());
        assert!(!lower::mesh_fast_translation());
        let unwound =
            std::panic::catch_unwind(|| lower::with_mesh_index_only(|| panic!("scope test")));
        assert!(unwound.is_err());
        assert!(!lower::mesh_fast_translation());
    }

    #[test]
    fn output_pruning_translation_preserves_layout_and_restores_scope() {
        use super::super::{emit, lower};
        let full = lower::with_mesh_output_mask(
            MeshOutputMask {
                vertex: vec![true; 4],
                primitive: vec![],
                packed_widths: None,
            },
            || fixture_fast_mesh(0, &[], emit),
        )
        .unwrap();
        let pruned = lower::with_mesh_output_mask(
            MeshOutputMask {
                vertex: vec![true, true, true, false],
                primitive: vec![],
                packed_widths: None,
            },
            || fixture_fast_mesh(0, &[], emit),
        )
        .unwrap();
        assert_eq!(full.mesh_emu, pruned.mesh_emu);
        assert_ne!(full.dxil, pruned.dxil);
        assert!(!lower::mesh_fast_translation());
        let unwound = std::panic::catch_unwind(|| {
            lower::with_mesh_output_mask(
                MeshOutputMask {
                    vertex: vec![],
                    primitive: vec![],
                    packed_widths: None,
                },
                || panic!("scope test"),
            )
        });
        assert!(unwound.is_err());
        assert!(!lower::mesh_fast_translation());
    }

    #[test]
    fn linked_prefixes_keep_sparse_lanes_and_move_the_position_guard() {
        use super::super::{emit, lower};
        let mut mask = MeshOutputMask {
            vertex: vec![true; 8],
            primitive: vec![],
            packed_widths: None,
        };
        let full = lower::with_mesh_output_mask(mask.clone(), || {
            fixture_mesh_with_varying(0, &[], true, emit)
        })
        .unwrap();
        let emu = full.mesh_emu.unwrap();
        assert!(packed_prefixes(&emu, &mut mask).is_none());
        // Only Z is read. The preceding X and Y still belong to the same record.
        mask.vertex[4..].copy_from_slice(&[false, false, true, false]);
        let packed = packed_prefixes(&emu, &mut mask).unwrap();
        assert_eq!(packed.vertex_dwords, 7);
        assert_eq!(packed.vertex_outputs[1].cols, 3);
        assert_eq!(
            packed.position_guard_layout(),
            Some((28, packed.index_bytes()))
        );
        let cs = lower::with_mesh_output_mask(mask.clone(), || {
            fixture_mesh_with_varying(0, &[], true, emit)
        })
        .unwrap();
        assert_eq!(cs.mesh_emu.as_ref(), Some(&packed));
        assert_ne!(cs.dxil, full.dxil);
        assert!(!lower::mesh_fast_translation());
        let mut reversed = emu.clone();
        reversed.vertex_outputs.reverse();
        reversed.vertex_outputs[0].dword_offset = 0;
        reversed.vertex_outputs[1].dword_offset = 4;
        mask.vertex.rotate_left(4);
        let moved = packed_prefixes(&reversed, &mut mask).unwrap();
        assert_eq!(
            moved.position_guard_layout(),
            Some((28, moved.index_bytes() + 12))
        );
        let mut malformed = emu.clone();
        malformed.vertex_outputs[1].dword_offset -= 1;
        assert!(packed_prefixes(&malformed, &mut mask).is_none());
        let mut per_primitive = emu;
        per_primitive.prim_dwords = 1;
        assert!(packed_prefixes(&per_primitive, &mut mask).is_none());
    }

    #[test]
    fn depth_packing_translates_matching_compute_and_unpack_layouts() {
        use super::super::{emit, lower};
        let full = lower::with_mesh_output_mask(
            MeshOutputMask {
                vertex: vec![true; 8],
                primitive: vec![],
                packed_widths: None,
            },
            || fixture_mesh_with_varying(0, &[], true, emit),
        )
        .unwrap();
        let packed =
            lower::with_mesh_depth_pack(|| fixture_mesh_with_varying(0, &[], true, emit)).unwrap();
        let expected = depth_packed_layout(full.mesh_emu.as_ref().unwrap()).unwrap();
        assert_eq!(packed.mesh_emu.as_ref(), Some(&expected));
        assert_eq!(expected.vertex_offset_bytes(), 4);
        assert_eq!(expected.group_bytes(), 52);
        assert_ne!(packed.dxil, full.dxil);
        let vs = unpack_vertex_shader(&expected, None).unwrap();
        assert!(Container::parse(&vs).is_ok());
        assert!(!lower::mesh_fast_translation());
        let unwound =
            std::panic::catch_unwind(|| lower::with_mesh_depth_pack(|| panic!("scope test")));
        assert!(unwound.is_err());
        assert!(!lower::mesh_fast_translation());
    }

    #[test]
    fn depth_packing_only_retains_complete_raster_position() {
        let mut emu = sample_emu();
        let mut attr = emu.vertex_outputs[0].clone();
        attr.kind = 0;
        attr.name = "TEXCOORD".into();
        emu.vertex_outputs[0].dword_offset = 4;
        emu.vertex_outputs.insert(0, attr.clone());
        emu.vertex_dwords = 8;
        emu.prim_outputs.push(attr);
        emu.prim_dwords = 4;
        let packed = depth_packed_layout(&emu).unwrap();
        assert_eq!(packed.position_guard_layout(), Some((16, 256)));
        assert_eq!(packed.group_bytes(), 1280);
        assert_eq!(emu.group_bytes(), 3328);
        let original = vertex_plan(&emu, None).unwrap();
        let reduced = vertex_plan(&packed, None).unwrap();
        assert_eq!(original.len(), reduced.len());
        assert_eq!(original[0].sig, reduced[0].sig);
        assert!(matches!(
            reduced[0].src,
            OutputSource::Vertex {
                dword_offset: 0,
                avail_cols: 4
            }
        ));
        assert!(unpack_vertex_shader(&packed, None).is_ok());
        assert!(depth_packed_layout(&packed).is_none());
        emu.prim_outputs[0].kind = 4;
        assert!(depth_packed_layout(&emu).is_none());
        let pos = SigElement {
            name: "SV_Position".into(),
            index: 0,
            kind: 3,
            comp: 9,
            interp: 4,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        };
        let unused = SigElement {
            name: "TEXCOORD".into(),
            kind: 0,
            ..pos.clone()
        };
        assert_eq!(
            super::super::lower::depth_packed_offsets(&[unused.clone(), pos], false),
            (vec![u32::MAX, 0], 4)
        );
        assert_eq!(
            super::super::lower::depth_packed_offsets(&[unused], true),
            (vec![u32::MAX], 0)
        );
    }

    #[test]
    fn output_pruning_retains_system_and_corner_attributes() {
        let mut emu = sample_emu();
        emu.vertex_dwords = 12;
        emu.prim_dwords = 4;
        let plan = vec![
            UnpackOutput {
                sig: SigElement {
                    name: "SV_Position".into(),
                    index: 0,
                    kind: 3,
                    comp: 9,
                    interp: 4,
                    row: Some(0),
                    col: 0,
                    cols: 4,
                    usage: 15,
                    half: false,
                },
                src: OutputSource::Vertex {
                    dword_offset: 0,
                    avail_cols: 4,
                },
            },
            UnpackOutput {
                sig: SigElement {
                    name: "TEXCOORD".into(),
                    index: 0,
                    kind: 0,
                    comp: 9,
                    interp: 2,
                    row: Some(1),
                    col: 0,
                    cols: 2,
                    usage: 3,
                    half: false,
                },
                src: OutputSource::Corner {
                    k: 2,
                    dword_offset: 6,
                    avail_cols: 2,
                },
            },
            UnpackOutput {
                sig: SigElement {
                    name: "TEXCOORD".into(),
                    index: 1,
                    kind: 0,
                    comp: 5,
                    interp: 1,
                    row: Some(2),
                    col: 0,
                    cols: 1,
                    usage: 1,
                    half: false,
                },
                src: OutputSource::Prim {
                    dword_offset: 2,
                    avail_cols: 1,
                },
            },
        ];
        let mask = output_mask(&emu, &plan).unwrap();
        assert_eq!(
            mask.vertex,
            vec![
                true, true, true, true, false, false, true, true, false, false, false, false
            ]
        );
        assert_eq!(mask.primitive, vec![false, false, true, false]);
        let shadow = mesh_output_mask(&emu, None).unwrap();
        assert_eq!(shadow.vertex.iter().filter(|&&v| v).count(), 4);
        assert!(!shadow.primitive.iter().any(|&v| v));
        assert!(mask.retains(false, 20));
    }

    fn output(src: OutputSource, comp: u8, cols: u8) -> UnpackOutput {
        UnpackOutput {
            sig: SigElement {
                name: "TEST".into(),
                index: 0,
                kind: 0,
                comp,
                interp: 2,
                row: Some(0),
                col: 0,
                cols,
                usage: 1,
                half: false,
            },
            src,
        }
    }

    #[test]
    fn pixel_reads_preserve_register_offsets_sparse_lanes_and_system_values() {
        let vertex = OutputSource::Vertex {
            dword_offset: 4,
            avail_cols: 3,
        };
        let mut input = output(vertex, 9, 3).sig;
        input.col = 1;
        for (usage, width) in [(0, 0), (1, 1), (2, 2), (5, 3)] {
            input.usage = usage;
            let bytes = super::super::container::signature(&[input.clone()], true);
            let parsed = super::super::parse_signature(&bytes, true)
                .unwrap()
                .remove(0);
            assert_eq!(parsed.usage, usage);
            assert_eq!(super::super::signature(&bytes).unwrap()[0].usage, 0);
            let src = trim_pixel_input(vertex, &parsed);
            assert!(
                matches!(src, OutputSource::Vertex { dword_offset: 4, avail_cols } if avail_cols == width)
            );
            let mut emu = sample_emu();
            emu.vertex_dwords = 7;
            let mask = output_mask(&emu, &[output(src, 9, 3)]).unwrap();
            assert_eq!(
                mask.vertex[4..].iter().filter(|&&x| x).count(),
                width as usize
            );
        }
        input.usage = 0;
        input.kind = 3;
        assert!(matches!(
            trim_pixel_input(vertex, &input),
            OutputSource::Vertex { avail_cols: 3, .. }
        ));
        input.kind = 0;
        input.half = true;
        assert!(matches!(
            trim_pixel_input(vertex, &input),
            OutputSource::Vertex { avail_cols: 3, .. }
        ));
    }

    #[test]
    fn vertex_planes_cover_each_word_once_without_padding() {
        for vertices in [1, 3, 31, 32, 63, 128, 255, 256] {
            for words in 16..=64 {
                let layout = VertexPlanes {
                    vertices,
                    tiled: false,
                    words,
                    start: 512,
                };
                let mut occupied = vec![false; (vertices * words) as usize];
                for slot in 0..words {
                    let (offset, pitch) = layout.layout(slot);
                    for vertex in 0..vertices {
                        let address = offset + vertex * pitch;
                        assert_eq!(address % 4, 0);
                        let index = ((address - layout.start) / 4) as usize;
                        assert!(!std::mem::replace(&mut occupied[index], true));
                        if slot % 4 != 3 && slot + 1 < words {
                            assert_eq!(layout.layout(slot + 1), (offset + 4, pitch));
                        }
                    }
                }
                assert!(occupied.into_iter().all(|x| x));
            }
        }
    }

    #[test]
    fn split_planes_keep_the_original_capacity_and_skip_short_or_uneven_records() {
        for (vertices, words) in [(64, 32), (127, 32), (128, 20), (128, 31), (128, 47)] {
            let layout = VertexPlanes::new(vertices, words, 512, true);
            assert!(!layout.tiled);
            assert_eq!(layout.vertices, vertices);
        }
        for words in [24, 25, 26, 32, 46, 52, 56] {
            let layout = VertexPlanes::new(128, words, 512, true);
            assert!(layout.tiled);
            assert!(!VertexPlanes::new(128, words, 512, false).tiled);
            let (last, stride) = layout.layout(words - 1);
            assert_eq!(last + 63 * stride + 4, 512 + 64 * words * 4);
            assert_eq!(layout.layout(4).0, 512 + 64 * 16);
        }
    }

    #[test]
    fn planar_reads_preserve_corner_and_vertex_channels_across_boundaries() {
        for words in 16..=64 {
            let mut plan = Vec::new();
            for offset in (0..words).rev() {
                let cols = (words - offset).min(4) as u8;
                plan.push(output(
                    OutputSource::Vertex {
                        dword_offset: offset,
                        avail_cols: cols,
                    },
                    9,
                    4,
                ));
                plan.push(output(
                    OutputSource::Corner {
                        k: offset % 3,
                        dword_offset: offset,
                        avail_cols: cols,
                    },
                    5,
                    4,
                ));
            }
            plan.push(output(
                OutputSource::Prim {
                    dword_offset: 3,
                    avail_cols: 4,
                },
                9,
                4,
            ));
            let (loads, selected) = plan_loads(&plan, true);
            for (id, first) in selected.into_iter().enumerate() {
                let (base, offset, cols) = match plan[id].src {
                    OutputSource::Vertex {
                        dword_offset,
                        avail_cols,
                    } => (LoadBase::Vertex, dword_offset, avail_cols),
                    OutputSource::Corner {
                        k,
                        dword_offset,
                        avail_cols,
                    } => (LoadBase::Corner(k), dword_offset, avail_cols),
                    OutputSource::Prim {
                        dword_offset,
                        avail_cols,
                    } => (LoadBase::Prim, dword_offset, avail_cols),
                    _ => unreachable!(),
                };
                for col in 0..cols {
                    let (index, lane) = attribute_channel(first.unwrap(), col);
                    let load = loads[index];
                    assert_eq!(load.base, base);
                    assert_eq!(load.float, plan[id].sig.comp == 9);
                    assert!(lane < u32::from(load.cols));
                    assert_eq!(load.offset + lane, offset + u32::from(col));
                    if base == LoadBase::Prim {
                        assert_eq!((load.offset, load.cols), (3, 4));
                    } else {
                        assert!(load.offset % 4 + u32::from(load.cols) <= 4);
                        assert!(load.offset + u32::from(load.cols) <= words);
                    }
                }
            }
        }
    }

    #[test]
    fn packed_loads_reconstruct_straddling_and_overlapping_attributes() {
        let requests = [(10, 3), (13, 3), (4, 3), (7, 3), (6, 4), (12, 4), (15, 2)];
        let plan = requests.map(|(dword_offset, avail_cols)| {
            output(
                OutputSource::Vertex {
                    dword_offset,
                    avail_cols,
                },
                9,
                4,
            )
        });
        let (pair, _) = attribute_loads(&plan[..2]);
        assert_eq!(pair.iter().map(|l| l.cols).collect::<Vec<_>>(), [3, 3]);
        let (loads, selected) = attribute_loads(&plan);
        assert_eq!(
            loads.iter().map(|l| (l.offset, l.cols)).collect::<Vec<_>>(),
            [(4, 4), (8, 4), (12, 4), (16, 1)]
        );
        for ((offset, cols), first) in requests.into_iter().zip(selected) {
            for c in 0..cols {
                let (index, channel) = attribute_channel(first.unwrap(), c);
                assert!(channel < u32::from(loads[index].cols));
                assert_eq!(loads[index].offset + channel, offset + u32::from(c));
            }
        }
        let mut emu = sample_emu();
        emu.vertex_dwords = 17;
        let mask = output_mask(&emu, &plan).unwrap();
        assert!(mask.vertex[4..].iter().all(|used| *used));
        emu.vertex_dwords = 16;
        assert!(output_mask(&emu, &plan).is_err());
    }

    #[test]
    fn attribute_loads_coalesce_only_contiguous_matching_records() {
        let vertex = |offset, avail| OutputSource::Vertex {
            dword_offset: offset,
            avail_cols: avail,
        };
        let plan = vec![
            output(vertex(7, 1), 9, 1),
            output(vertex(4, 3), 9, 3),
            output(vertex(5, 1), 9, 1),
            output(vertex(8, 1), 9, 1),
            output(vertex(10, 1), 9, 1),
            output(vertex(4, 1), 5, 1),
            output(
                OutputSource::Prim {
                    dword_offset: 4,
                    avail_cols: 1,
                },
                9,
                1,
            ),
            output(
                OutputSource::Corner {
                    k: 0,
                    dword_offset: 4,
                    avail_cols: 1,
                },
                9,
                1,
            ),
            output(
                OutputSource::Corner {
                    k: 1,
                    dword_offset: 4,
                    avail_cols: 1,
                },
                9,
                1,
            ),
            output(OutputSource::Zero, 9, 4),
            output(vertex(4, 0), 9, 2),
        ];
        let (loads, selected) = attribute_loads(&plan);
        assert_eq!(loads.len(), 7);
        let (group, channel) = selected[0].unwrap();
        assert_eq!(
            loads[group],
            AttributeLoad {
                base: LoadBase::Vertex,
                float: true,
                offset: 4,
                cols: 4
            }
        );
        assert_eq!(channel, 3);
        assert_eq!(selected[1], Some((group, 0)));
        assert_eq!(selected[2], Some((group, 1)));
        assert_ne!(selected[3].unwrap().0, group);
        assert_ne!(selected[4].unwrap().0, selected[3].unwrap().0);
        for i in 5..9 {
            assert_ne!(selected[i].unwrap().0, group);
        }
        assert_eq!(selected[9], None);
        assert_eq!(selected[10], None);
    }

    #[test]
    fn indexed_plan_rejects_primitive_and_corner_dependencies() {
        let emu = sample_emu();
        let plan = build_output_plan(&emu, None).unwrap();
        assert!(indexed_unpack_plan(&plan));
        for src in [
            OutputSource::Prim {
                dword_offset: 0,
                avail_cols: 1,
            },
            OutputSource::Corner {
                k: 0,
                dword_offset: 0,
                avail_cols: 1,
            },
            OutputSource::Weights,
        ] {
            let out = UnpackOutput {
                sig: plan[0].sig.clone(),
                src,
            };
            assert!(!indexed_unpack_plan(&[out]));
        }
        let dxil = unpack_vertex_shader_indexed(&emu, None).unwrap();
        assert!(Container::parse(&dxil).is_ok());
        assert_eq!(emu.position_guard_layout(), Some((16, 64 * 4)));
        let mut malformed = emu.clone();
        malformed.vertex_outputs[0].dword_offset = 1;
        assert_eq!(malformed.position_guard_layout(), None);
    }

    #[test]
    fn packed_power_of_two_index_mask_matches_all_three_range_checks() {
        for index_mask in [0x1ff, 0x3ff] {
            for vertices in [1u32, 2, 4, 8, 16, 32, 64, 128, 256, 512] {
                let mask = packed_invalid_mask(vertices, index_mask).unwrap();
                let reference = |v: u32| {
                    v & 0x8000_0000 != 0 || (0..3).any(|k| (v >> (k * 10)) & index_mask >= vertices)
                };
                for lane in 0..3 {
                    for val in 0..1024 {
                        let packed = val << (lane * 10);
                        assert_eq!(packed & mask != 0, reference(packed));
                        assert_eq!(
                            (packed | 0x8000_0000) & mask != 0,
                            reference(packed | 0x8000_0000)
                        );
                    }
                }
                let mut rng = 1u32;
                for _ in 0..65536 {
                    rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                    assert_eq!(rng & mask != 0, reference(rng));
                }
            }
            for v in [0, 3, 48, 63, 65, 511, 513, 1024] {
                assert!(packed_invalid_mask(v, index_mask).is_none());
            }
        }
    }

    #[test]
    fn unpack_vs_depth_only_builds_valid_dxil_container() {
        let emu = sample_emu();
        let dxil = unpack_vertex_shader(&emu, None).expect("unpack vs");
        let c = Container::parse(&dxil).expect("valid dxbc container");
        let isg = super::super::signature(c.part(FourCC::ISG1).expect("ISG1").data).unwrap();
        let osg = super::super::signature(c.part(FourCC::OSG1).expect("OSG1").data).unwrap();
        assert_eq!(isg.len(), 1);
        assert_eq!(isg[0].name, "SV_VertexID");
        assert!(osg.iter().any(|e| e.kind == 3 && e.cols == 4));
    }

    #[test]
    fn psv_input_interpolation_round_trip() {
        use super::super::container::{Psv, psv};
        let inputs = [SigElement {
            name: "TEXCOORD".into(),
            index: 0,
            kind: 0,
            comp: 9,
            interp: 5,
            row: Some(2),
            col: 2,
            cols: 2,
            usage: 3,
            half: false,
        }];
        let bytes = psv(&Psv {
            stage: 0,
            flag: false,
            inputs: &inputs,
            outputs: &[],
            prims: &[],
            mesh: None,
            geometry: None,
            bindings: &[],
            threads: [0; 3],
            wave_size: None,
            deps: None,
        });
        assert_eq!(psv_input_interps(&bytes), vec![(2, 2, 0, 5)]);
        assert!(psv_input_interps(&bytes[..bytes.len() - 2]).is_empty());
    }

    #[test]
    fn primitive_semantic_wins_over_vertex_row_alias() {
        let mut emu = sample_emu();
        let mut tex = emu.vertex_outputs[0].clone();
        tex.kind = 0;
        tex.name = "TEXCOORD".into();
        tex.row = Some(1);
        tex.cols = 1;
        let mut mat = tex.clone();
        mat.name = "MATERIAL".into();
        mat.dword_offset = 7;
        emu.vertex_outputs.push(tex);
        emu.prim_outputs.push(mat);
        let pi = SigElement {
            name: "MATERIAL".into(),
            index: 0,
            kind: 0,
            comp: 5,
            interp: 1,
            row: Some(1),
            col: 0,
            cols: 1,
            usage: 1,
            half: false,
        };
        let (output, primitive, exact) = find_mesh_output(&emu, &pi).unwrap();
        assert!(primitive && exact);
        assert_eq!(output.dword_offset, 7);
    }

    #[test]
    fn group_bytes_layout_is_consistent() {
        let emu = sample_emu();
        assert_eq!(emu.index_bytes(), 256);
        assert_eq!(emu.vertex_offset_bytes(), 256);
        assert_eq!(emu.vertex_stride_bytes(), 16);
        assert_eq!(emu.prim_offset_bytes(), 256 + 64 * 16);
        assert_eq!(emu.group_bytes(), 256 + 64 * 16);
        assert_eq!(emu.fast_group_bytes(), 256);
        let mut with_primitives = emu.clone();
        with_primitives.prim_dwords = 3;
        assert_eq!(with_primitives.fast_group_bytes(), 1024);
        assert_eq!(with_primitives.group_bytes(), 2048);
    }
}
