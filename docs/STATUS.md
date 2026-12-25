# Linux compatibility and performance

Testing on 18 December 2026 covered one Xbox Series title on one RDNA1
system. The player completed the first mission, landed the Dodo and
loaded a copy of the subsequent Key Lento save. Other titles, GPUs and
full playthroughs remain unverified.

## Radeon profile coverage

Synthetic PCI IDs exercise the planner for RX 6000, 7000 and 9000 cards
and selected RDNA2 and RDNA3 APUs. Launcher tests simulate changing cards,
refreshing the plan and launching through a test Proton command. They
verify cache selection and setup behavior. They cannot establish driver
stability, image quality or frame rates on those devices.

## RDNA1 driver transition

A GE-Proton11-19 device probe on RX 5700 loaded the imported Mesa 26.3.1
library. D3D12 OPTIONS3 reported barycentrics and OPTIONS7 reported no
mesh tier. Gameplay, image quality and performance with this combination
remain unverified. The gameplay results below predate the driver change.

## Tested setup

| Component | Configuration |
| --- | --- |
| CPU and memory | Ryzen 5 5600, 16 GB RAM |
| GPU | Radeon RX 5700, 8 GB VRAM |
| OS and storage | Arch Linux, kernel 7.3.8-arch1-1, ext4 |
| Graphics | Mesa RADV 26.3.2, GE-Proton11-19, VKD3D-Proton 3.2 |
| Game | Series S, 1280×720 internal, 1920×1080 output with the title's upscaler |
| Rendering | Mesh and barycentric fallback, no hardware ray tracing, async compute and frame generation off |

## What to expect

- **Startup** can take several minutes after shader changes. Prepared
  pipelines can load much faster on a subsequent run.
- **Graphics** still show bright windows and occasional reflection artifacts.
  Barn lighting, post-flight reflections and dropped indirect draws need
  further investigation. Mesh emulation worked on the test card.
- **Stability** improved enough to complete the mission after a streaming
  pool fix. An earlier save failed to load. Keep [separate backups](GUIDE.md#protect-your-saves).
  Enabling asynchronous compute caused a GPU reset on the test system.
- **Memory** remains a constraint. During a longer mission retry, free
  swap fell to 0.55 GiB at minute 70. Short indoor samples cannot establish
  long-term stability.

## Indoor performance

These stationary bedroom samples used the 64×36 grid and measured actual
presented frames. The 1% low describes the slowest one percent of frames.
Lower P99 frame times indicate fewer long frames.

| Test | Duration | Average FPS | 1% low FPS | P99 frame time |
| --- | ---: | ---: | ---: | ---: |
| Default uploads | 26 s | 21.12 | 18.45 | 52.33 ms |
| Graphics queue uploads | 26 s | 20.86 | 19.08 | 51.42 ms |
| Experimental guard trimming and selective compute preparation | 30 s | 23.32 | 19.55 | 47.61 ms |

The last run used a slightly different camera and draw count. These
results do not isolate a speedup or establish sustained 30 FPS. The
last sample averaged 97% GPU utilization and peaked at 7.06 GiB of process
resident memory and 6.38 GiB of device-wide VRAM use.

See [implementation and measurement details](vodka.md) for test revisions,
cache behavior and limitations. [Earlier Linux test results](history/linux-status.md)
cover the engine used before the Vodka integration.
