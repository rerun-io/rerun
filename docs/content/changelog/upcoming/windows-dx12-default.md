---
title: DirectX 12 is the default graphics backend on Windows
type: feature
---

### DirectX 12 is the default graphics backend on Windows

The native Viewer now renders with DirectX 12 on Windows, instead of Vulkan.
It now also runs on Windows virtual machines that only have a DirectX 12 driver.
Vulkan and OpenGL remain as fallbacks when DirectX 12 is not available.

If you see graphics problems on Windows, you can switch back to Vulkan:

```powershell
rerun --renderer=vulkan
```

or, also for a Viewer spawned from the SDK, set the `WGPU_BACKEND` environment variable:

```powershell
$env:WGPU_BACKEND = "vulkan"
```

See [Graphics issues](../getting-started/install-rerun.md#graphics-issues) for details.
