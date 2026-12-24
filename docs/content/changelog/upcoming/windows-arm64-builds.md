---
title: Windows ARM64 builds
type: feature
---

### Windows ARM64 builds

Releases now include native Windows ARM64 builds of the Rerun Viewer and CLI (`rerun-cli-<version>-aarch64-pc-windows-msvc.exe`), and of the C SDK that the C++ SDK links against.
The C++ SDK picks the ARM64 library automatically when you build with an ARM64 MSVC compiler.

There is no Windows ARM64 Python wheel yet, because `pyarrow` doesn't publish Windows ARM64 wheels.
On Windows ARM64, use an x64 Python, which installs the x64 wheel and runs it under emulation.

Docs: ../integrations/distribute-viewer.md
