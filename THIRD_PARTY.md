# Third-Party Components & Licenses

Kreate itself is dual-licensed under **MIT OR Apache-2.0**. When built with
optional native accelerators, the following dynamically linked third-party
libraries may accompany release distributions:

## OpenCASCADE Technology (OCCT)
- **Feature flag**: `--features occt` (`crates/kreate-occt`)
- **License**: GNU Lesser General Public License v2.1 (LGPL-2.1) with the
  Open CASCADE Exception for dynamic linking.
- **Linkage**: Linked **dynamically** as separate shared libraries
  (`libTK*.so` / `libTK*.dylib` / `TK*.dll`) beside the Kreate executable so
  users may inspect or replace them in accordance with LGPL-2.1.
- **Source**: https://dev.opencascade.org/

## Intel Open Image Denoise (OIDN)
- **Loaded at runtime**: `crates/kreate-render/src/oidn.rs`
- **Version**: 2.5.1, with its modules for the processor and for NVIDIA, AMD
  and Intel graphics cards (Apple's on macOS)
- **License**: Apache-2.0
- **Source**: https://www.openimagedenoise.org/
- **Comes with**: oneTBB (`tbb12` / `libtbb`, Apache-2.0) for the processor,
  and for Intel graphics cards the runtime libraries of oneAPI DPC++
  (`sycl`, `ur_*`, `umf`). Their own notices are in
  `OpenImageDenoise-third-party*.txt` beside the program.
