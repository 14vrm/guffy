//! Shared by the Linux planner and the selected DXGI adapter.
//! Adapted from PengVIn d3d6687c, pengvin-vk/src/vk/host.rs (MenuFacts).
//! Narrow its ranges to exclude compute-only chips and preserve the Navi 33
//! exception. A generation is not a promise of any particular D3D12 feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    Rdna2,
    Rdna3,
    Rdna4,
}

pub fn generation(device: u32) -> Option<Generation> {
    use Generation::*;
    match device {
        0x73f0 | 0x7440..=0x749f => Some(Rdna3),
        0x15bf | 0x15c8 | 0x1900 | 0x150e | 0x1586 | 0x1114 => Some(Rdna3),
        0x73a0..=0x73ff | 0x7420..=0x743f => Some(Rdna2),
        0x163f | 0x1435 | 0x1506 | 0x1681 | 0x164e => Some(Rdna2),
        0x7550 | 0x7590 => Some(Rdna4),
        _ => None,
    }
}
