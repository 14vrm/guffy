# Güffy changelog

## 1.0.0 · 25 December 2026

- Install the Linux launcher as an AppImage or Flatpak. Choose a data folder
  during setup and keep the system graphics driver unchanged.
- Share graphics presets and individual settings between the launcher and
  the F10 menu. Navigate with touch, mouse, keyboard or controller.
- Switch button prompts automatically between PlayStation, Xbox and
  keyboard input. Keep a fixed layout through the input settings.
- Verify the private RADV driver on RDNA1 and separate shader caches by
  adapter on supported RDNA2 through RDNA4 devices.
- Check GPU policy on Linux and retain the previous runtime log for
  troubleshooting shader startup.

## Vodka integration · 18 December 2026

- Integrated the Vodka 0.7.7 runtime and Legacy rendering changes behind
  Güffy's existing Linux setup and Proton launch workflow.
- Added automatic mesh shader and barycentric fallback selection. The
  RDNA1 profile uses a 64×36 lighting grid with asynchronous compute off.
- Precompiled ambient lighting shaders for Wine and adjusted streaming
  pool capacity for the tested title build.
- Updated shader cache identity, bounded optional compiler analysis and
  reduced repeated work during shader translation.

See the [compatibility report](docs/STATUS.md) for test results and
[the update guide](docs/GUIDE.md#updates) for existing installations.

## Earlier work

- [Linux test history before Vodka](docs/history/linux-status.md)
- [Upstream KLBF Lab patch notes](docs/history/klbf-changelog.md)
- [Upstream Windows instructions](docs/history/klbf-windows.md)
