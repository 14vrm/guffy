use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;

use crate::host::HostList;

const RESOLVE: &[u8] = b"CS_ScreenProbes_TemporalResolve";
pub(crate) const SLOT: u8 = 1;
pub(crate) const OFFSET: u32 = 176;
// RGB9E5 shared exponent 15 scales each 307 mantissa to about 0.6.
const LIGHT: u32 = (15 << 27) | (307 << 18) | (307 << 9) | 307;

pub(crate) fn selected(container: &[u8]) -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("VICTORY_AMBIENT").is_some_and(|v| v == "1"))
        && container.windows(RESOLVE.len()).any(|w| w == RESOLVE)
}

pub(crate) fn compatible_view(words: [u32; 10]) -> bool {
    words[0] == DXGI_FORMAT_R32_UINT.0 as u32
        && words[1] == D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32
        && words[2..4] == [0, 0]
}

pub(crate) fn compatible_gi_view(words: &[u32; 10]) -> bool {
    words[1] == D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32 && words[2..4] == [0, 0]
}

pub(crate) fn record(list: &HostList, texture: &ID3D12Resource) -> windows::core::Result<()> {
    let device = &crate::host::host()
        .ok_or_else(windows::core::Error::empty)?
        .device;
    // SAFETY: live 2D UAV in its unordered-access state and an open list.
    unsafe {
        let make_heap = |flags| -> windows::core::Result<ID3D12DescriptorHeap> {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                Flags: flags,
                ..Default::default()
            })
        };
        let gpu = make_heap(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)?;
        let cpu = make_heap(D3D12_DESCRIPTOR_HEAP_FLAG_NONE)?;
        let cpu_handle = cpu.GetCPUDescriptorHandleForHeapStart();
        device.CreateUnorderedAccessView(texture, None, None, cpu_handle);
        device.CreateUnorderedAccessView(
            texture,
            None,
            None,
            gpu.GetCPUDescriptorHandleForHeapStart(),
        );
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::transmute_copy(texture),
                }),
            },
        };
        list.keep(&gpu);
        list.keep(&cpu);
        list.keep(texture);
        list.list.SetDescriptorHeaps(&[Some(gpu.clone())]);
        list.list.ResourceBarrier(std::slice::from_ref(&barrier));
        list.list.ClearUnorderedAccessViewUint(
            gpu.GetGPUDescriptorHandleForHeapStart(),
            cpu_handle,
            texture,
            &[LIGHT, 0, 0, 0],
            &[],
        );
        list.list.ResourceBarrier(&[barrier]);
    }
    Ok(())
}

/// Clear a complete, single-mip UAV texture to the optional GI stand-in.
/// Restricting this to a view that covers the whole resource keeps the
/// fallback from overwriting unrelated mips or array slices.
pub(crate) fn record_gi_standin(
    list: &HostList,
    texture: &ID3D12Resource,
    format: u32,
    rgba: [f32; 4],
) -> windows::core::Result<bool> {
    let d = unsafe { texture.GetDesc() };
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.DepthOrArraySize != 1
        || d.MipLevels != 1
        || d.SampleDesc.Count != 1
        || !d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
    {
        return Ok(false);
    }
    let (values, float) = match format {
        42 => ([pack_r9g9b9e5(rgba), 0, 0, 0], false),
        2 | 10 | 11 | 24 | 26 | 28 | 87 => (rgba.map(f32::to_bits), true),
        _ => return Ok(false),
    };
    let host = crate::host::host().ok_or_else(windows::core::Error::empty)?;
    unsafe {
        let heap = |flags| -> windows::core::Result<ID3D12DescriptorHeap> {
            host.device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    Flags: flags,
                    ..Default::default()
                })
        };
        let gpu = heap(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)?;
        let cpu = heap(D3D12_DESCRIPTOR_HEAP_FLAG_NONE)?;
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(format as i32),
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let cpu_at = cpu.GetCPUDescriptorHandleForHeapStart();
        host.device
            .CreateUnorderedAccessView(texture, None, Some(&desc), cpu_at);
        host.device.CreateUnorderedAccessView(
            texture,
            None,
            Some(&desc),
            gpu.GetCPUDescriptorHandleForHeapStart(),
        );
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::transmute_copy(texture),
                }),
            },
        };
        list.keep(&gpu);
        list.keep(&cpu);
        list.keep(texture);
        list.list.SetDescriptorHeaps(&[Some(gpu.clone())]);
        list.list.ResourceBarrier(std::slice::from_ref(&barrier));
        let gpu_at = gpu.GetGPUDescriptorHandleForHeapStart();
        if float {
            list.list.ClearUnorderedAccessViewFloat(
                gpu_at,
                cpu_at,
                texture,
                &values.map(f32::from_bits),
                &[],
            );
        } else {
            list.list
                .ClearUnorderedAccessViewUint(gpu_at, cpu_at, texture, &values, &[]);
        }
        list.list.ResourceBarrier(&[barrier]);
    }
    Ok(true)
}

pub(crate) fn gi_standin_color() -> Option<[f32; 4]> {
    static COLOR: OnceLock<Option<[f32; 4]>> = OnceLock::new();
    *COLOR.get_or_init(|| {
        let raw = std::env::var("VICTORY_GI_STANDIN").ok()?;
        let raw = raw.trim();
        let color = match raw {
            "" | "0" | "off" | "false" => None,
            "1" | "on" | "true" => Some([0.04, 0.05, 0.07, 1.0]),
            _ => {
                let values: Vec<f32> = raw
                    .split(',')
                    .map(str::trim)
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .ok()?;
                match values.as_slice() {
                    [v] if v.is_finite() && *v >= 0.0 => Some([*v, *v, *v, 1.0]),
                    [r, g, b] if [r, g, b].iter().all(|v| v.is_finite() && **v >= 0.0) => {
                        Some([*r, *g, *b, 1.0])
                    }
                    _ => None,
                }
            }
        };
        if let Some(color) = color {
            tracing::info!(?color, "VICTORY_GI_STANDIN active for final-gather outputs");
        }
        color
    })
}

fn pack_r9g9b9e5(rgb: [f32; 4]) -> u32 {
    const MAX: f32 = 65_408.0;
    let [r, g, b] = [rgb[0], rgb[1], rgb[2]];
    let [r, g, b] = [r, g, b].map(|v| {
        if v.is_finite() {
            v.clamp(0.0, MAX)
        } else {
            0.0
        }
    });
    let max = r.max(g).max(b);
    if max == 0.0 {
        return 0;
    }
    let mut exponent = (max.log2().floor() as i32).max(-16) + 16;
    let mut scale = 2.0_f32.powi(exponent - 15 - 9);
    if (max / scale + 0.5).floor() as i32 == 512 {
        exponent += 1;
        scale *= 2.0;
    }
    let quantize = |v: f32| ((v / scale + 0.5).floor() as u32).min(511);
    quantize(r) | (quantize(g) << 9) | (quantize(b) << 18) | ((exponent.clamp(0, 31) as u32) << 27)
}

pub(crate) fn compatible_texture(d: &D3D12_RESOURCE_DESC) -> bool {
    d.Format == DXGI_FORMAT_R32_UINT
        && d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && d.DepthOrArraySize == 1
        && d.MipLevels == 1
        && d.SampleDesc.Count == 1
        && d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
}

#[cfg(test)]
mod gi_tests {
    #[test]
    fn packs_rgb9e5_light_values() {
        assert_eq!(super::pack_r9g9b9e5([0.0; 4]), 0);
        let packed = super::pack_r9g9b9e5([1.0; 4]);
        let exponent = (packed >> 27) as i32;
        let mantissa = packed & 0x1ff;
        let decoded = mantissa as f32 * 2.0_f32.powi(exponent - 15 - 9);
        assert!((decoded - 1.0).abs() < 0.01);
        assert_eq!(
            super::pack_r9g9b9e5([f32::NAN, f32::INFINITY, -1.0, 0.0]),
            0
        );
    }
}

#[cfg(all(test, feature = "diagnostics"))]
mod tests {
    use super::*;

    #[test]
    fn writes_packed_light_to_every_texel() {
        let host = crate::host::host().unwrap();
        let list = host.new_list().unwrap();
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: fresh synthetic texture and a readback after its UAV work.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: 3,
                        Height: 2,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_R32_UINT,
                        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    None,
                    &mut texture,
                )
                .unwrap();
            let texture = texture.unwrap();
            assert!(compatible_texture(&texture.GetDesc()));
            record(&list, &texture).unwrap();
            list.list.ResourceBarrier(&[crate::host::transition(
                &texture,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (back, layout) =
                crate::capture::read_back(&host.device, &list.list, &texture).unwrap();
            list.close();
            host.execute(&[&list]);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            for y in 0..2 {
                let offset = layout.Offset as usize + y * layout.Footprint.RowPitch as usize;
                let row = data
                    .cast::<u8>()
                    .add(offset)
                    .cast::<[u32; 3]>()
                    .read_unaligned();
                assert_eq!(row, [0x7cce_6733; 3]);
            }
            back.Unmap(0, None);
        }
    }

    #[test]
    fn gi_standin_clears_a_packed_texture_on_the_host() {
        let host = crate::host::host().unwrap();
        let list = host.new_list().unwrap();
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: synthetic UAV texture and readback are held through execution.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: 3,
                        Height: 2,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_R32_UINT,
                        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    None,
                    &mut texture,
                )
                .unwrap();
            let texture = texture.unwrap();
            assert!(record_gi_standin(&list, &texture, 42, [0.04, 0.05, 0.07, 1.0]).unwrap());
            list.list.ResourceBarrier(&[crate::host::transition(
                &texture,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (back, layout) =
                crate::capture::read_back(&host.device, &list.list, &texture).unwrap();
            list.close();
            host.execute(&[&list]);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let expected = pack_r9g9b9e5([0.04, 0.05, 0.07, 1.0]);
            for y in 0..2 {
                let offset = layout.Offset as usize + y * layout.Footprint.RowPitch as usize;
                let row = data
                    .cast::<u8>()
                    .add(offset)
                    .cast::<[u32; 3]>()
                    .read_unaligned();
                assert_eq!(row, [expected; 3]);
            }
            back.Unmap(0, None);
        }
    }
}
