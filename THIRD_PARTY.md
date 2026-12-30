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

## MakeHuman figure data
- **Built in**: `crates/kreate-human/src/human.bin`, what Add ▸ Person is made
  from. `crates/kreate-human/tools/build_data.py` makes it from the originals.
- **From**: the base mesh, targets, textures and weights of MakeHuman, as they
  come with MPFB2, and the Face Units pack by Mika Suominen for the expressions
- **License**: CC0 1.0 (public domain dedication)
- **Source**: https://static.makehumancommunity.org/

## Google GNM figure data
- **Built in**: `crates/kreate-human/src/scan.bin`, what Add ▸ Scanned Person is
  made from. `crates/kreate-human/tools/build_scan.py` makes it from the
  originals.
- **From**: the GNM Body and GNM Head models, version 4, and the identity
  decoder of GNM Head's semantic sampler. Copyright Google LLC
- **Changed**: the body is dressed in a suit, and what the suit covers is not
  kept; the sliders for age, build and proportions are MakeHuman's, fitted to
  it; the shapes are fewer and rounded; lashes and other texture coordinates are
  added
- **License**: Apache-2.0 (the text is in `LICENSE-APACHE`)
- **Source**: https://github.com/google/GNM
- **Comes with**: the movements of the tongue, adapted from work by Salvador
  Medina under the MIT License:

  > Copyright (c) 2022 Salvador Medina
  >
  > Permission is hereby granted, free of charge, to any person obtaining a copy
  > of this software and associated documentation files (the "Software"), to deal
  > in the Software without restriction, including without limitation the rights
  > to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  > copies of the Software, and to permit persons to whom the Software is
  > furnished to do so, subject to the following conditions:
  >
  > The above copyright notice and this permission notice shall be included in
  > all copies or substantial portions of the Software.
  >
  > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  > IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  > FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  > AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  > LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  > OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  > SOFTWARE.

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

## Symphonia
- **Built in**: `crates/kreate-voice`, which reads sound files, and the sound of
  MP4 files, with it
- **Version**: 0.6, unchanged
- **License**: Mozilla Public License 2.0 (https://mozilla.org/MPL/2.0/)
- **Source**: https://github.com/pdeljanov/Symphonia

# Fetched by the user

None of what follows is in Kreate or comes with it. Object ▸ Animation ▸ Make
Motion fetches it from where its makers give it away, once the user has
accepted the licenses, into Kreate's folder on that computer, and removes it
again. `crates/kreate-voice/src/kit.rs` names every file with its size and its
SHA-256.

## Audio2Face-3D
- **What for**: a voice into the movement of a face
- **Version**: v3.0, by NVIDIA Corporation
- **License**: NVIDIA Open Model License
  (https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/)
- **From**: https://huggingface.co/nvidia/Audio2Face-3D-v3.0

## ONNX Runtime
- **What for**: runs Audio2Face-3D
- **Version**: 1.23.2, by Microsoft Corporation
- **License**: MIT
- **From**: https://github.com/microsoft/onnxruntime
