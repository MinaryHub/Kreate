#!/usr/bin/env python3
"""Recursively bundles transitive Windows DLL dependencies for Kreate.

Parses PE32 / PE32+ Import and Delay-Load Import tables starting from every
`.exe` and `.dll` already in `--dist`, recursively copies matching DLLs found in
`--search-dir` (for example conda-forge's `occt-env/Library/bin`), and optionally
bundles MSVC C++ runtime DLLs (`vcruntime140*.dll`, `msvcp140*.dll`,
`concrt140.dll`) from System32 so Kreate launches on clean Windows machines
without extra redistributables.

Fails with a non-zero exit code if any non-Windows DLL remains unresolved.
"""

from __future__ import annotations

import argparse
import os
import shutil
import struct
import subprocess
import sys
from collections import deque
from pathlib import Path

# MSVC C++ runtime DLLs that are safe and helpful to ship beside kreate.exe so
# users without the Visual C++ Redistributable installed do not hit missing-DLL
# startup errors.
MSVC_RUNTIME_DLLS = {
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "msvcp140.dll",
    "msvcp140_1.dll",
    "msvcp140_2.dll",
    "concrt140.dll",
}

# Standard Windows OS DLLs that live in System32 and must never be bundled.
SYSTEM_DLL_PREFIXES = (
    "api-ms-win-",
    "ext-ms-win-",
)

SYSTEM_DLLS = {
    "advapi32.dll",
    "avrt.dll",
    "bcrypt.dll",
    "bcryptprimitives.dll",
    "cfgmgr32.dll",
    "comctl32.dll",
    "comdlg32.dll",
    "credui.dll",
    "crypt32.dll",
    "d2d1.dll",
    "d3d11.dll",
    "d3d12.dll",
    "d3d9.dll",
    "d3dcompiler_47.dll",
    "dbghelp.dll",
    "dnsapi.dll",
    "dwmapi.dll",
    "dwrite.dll",
    "dxgi.dll",
    "gdi32.dll",
    "glu32.dll",
    "hid.dll",
    "imm32.dll",
    "iphlpapi.dll",
    "kernel32.dll",
    "kernelbase.dll",
    "mfplat.dll",
    "mpr.dll",
    "msimg32.dll",
    "msvcrt.dll",
    "ncrypt.dll",
    "netapi32.dll",
    "normaliz.dll",
    "ntdll.dll",
    "ole32.dll",
    "oleaut32.dll",
    "opengl32.dll",
    "pdh.dll",
    "powrprof.dll",
    "propsys.dll",
    "psapi.dll",
    "rpcrt4.dll",
    "schannel.dll",
    "secur32.dll",
    "setupapi.dll",
    "shell32.dll",
    "shlwapi.dll",
    "ucrtbase.dll",
    "user32.dll",
    "userenv.dll",
    "uxtheme.dll",
    "version.dll",
    "wevtapi.dll",
    "winhttp.dll",
    "wininet.dll",
    "winmm.dll",
    "wintrust.dll",
    "wldap32.dll",
    "ws2_32.dll",
    "wsock32.dll",
    "wtsapi32.dll",
}

# What a graphics card's own driver brings: NVIDIA's CUDA, AMD's HIP, Intel's
# Level Zero. The modules of Open Image Denoise that want one are loaded only
# where it is there, and this computer need not have the card.
DRIVER_DLLS = {
    "nvcuda.dll",
    "amdhip64_7.dll",
    "ze_loader.dll",
}


def _rva_to_offset(rva: int, sections: list[tuple[int, int, int, int]]) -> int | None:
    for vaddr, vsize, raw_ptr, raw_size in sections:
        span = max(vsize, raw_size)
        if vaddr <= rva < vaddr + span:
            off = raw_ptr + (rva - vaddr)
            if off < raw_ptr + raw_size:
                return off
    return None


def _read_cstr(data: bytes, offset: int) -> str:
    end = data.find(b"\x00", offset)
    if end == -1:
        end = len(data)
    return data[offset:end].decode("ascii", errors="replace")


def parse_pe_imports(path: Path) -> list[str]:
    """Return DLL names imported by a PE32 or PE32+ executable/DLL."""
    data = path.read_bytes()
    if len(data) < 0x40 or data[:2] != b"MZ":
        return []
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_off + 24 > len(data) or data[pe_off : pe_off + 4] != b"PE\x00\x00":
        return []

    num_sections = struct.unpack_from("<H", data, pe_off + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe_off + 20)[0]
    opt_off = pe_off + 24
    if opt_off + opt_size > len(data):
        return []

    magic = struct.unpack_from("<H", data, opt_off)[0]
    if magic == 0x10B:  # PE32
        dd_off = opt_off + 96
        num_dd = struct.unpack_from("<I", data, opt_off + 92)[0]
    elif magic == 0x20B:  # PE32+
        dd_off = opt_off + 112
        num_dd = struct.unpack_from("<I", data, opt_off + 108)[0]
    else:
        return []

    sec_off = opt_off + opt_size
    sections: list[tuple[int, int, int, int]] = []
    for i in range(num_sections):
        base = sec_off + i * 40
        if base + 40 > len(data):
            break
        vsize, vaddr, raw_size, raw_ptr = struct.unpack_from("<IIII", data, base + 8)
        sections.append((vaddr, vsize, raw_ptr, raw_size))

    imports: list[str] = []

    # Data Directory 1: IMAGE_DIRECTORY_ENTRY_IMPORT (20-byte descriptors)
    if num_dd > 1 and dd_off + 16 <= len(data):
        imp_rva, _imp_size = struct.unpack_from("<II", data, dd_off + 8)
        if imp_rva:
            off = _rva_to_offset(imp_rva, sections)
            while off is not None and off + 20 <= len(data):
                orig_thunk, _ts, _fwd, name_rva, first_thunk = struct.unpack_from("<IIIII", data, off)
                if orig_thunk == 0 and name_rva == 0 and first_thunk == 0:
                    break
                name_off = _rva_to_offset(name_rva, sections)
                if name_off is not None:
                    dll = _read_cstr(data, name_off)
                    if dll:
                        imports.append(dll)
                off += 20

    # Data Directory 13: IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT (32-byte descriptors)
    if num_dd > 13 and dd_off + 14 * 8 <= len(data):
        dimp_rva, _dimp_size = struct.unpack_from("<II", data, dd_off + 13 * 8)
        if dimp_rva:
            off = _rva_to_offset(dimp_rva, sections)
            while off is not None and off + 32 <= len(data):
                attrs, name_rva = struct.unpack_from("<II", data, off)
                if name_rva == 0:
                    break
                # Bit 0 of grAttrs == 1 means RVAs (standard for PE32+); 0 means VAs.
                if attrs & 1:
                    name_off = _rva_to_offset(name_rva, sections)
                    if name_off is not None:
                        dll = _read_cstr(data, name_off)
                        if dll:
                            imports.append(dll)
                off += 32

    return imports


def is_system_dll(name_lower: str, system_dll_index: dict[str, Path]) -> bool:
    if name_lower in MSVC_RUNTIME_DLLS:
        return False
    if name_lower in SYSTEM_DLLS or name_lower in DRIVER_DLLS:
        return True
    if name_lower.startswith(SYSTEM_DLL_PREFIXES):
        return True
    return name_lower in system_dll_index


def index_dlls(dirs: list[Path]) -> dict[str, Path]:
    found: dict[str, Path] = {}
    for d in dirs:
        if not d.is_dir():
            continue
        for entry in d.iterdir():
            if entry.is_file() and entry.suffix.lower() == ".dll":
                found.setdefault(entry.name.lower(), entry)
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", required=True, type=Path, help="Distribution directory containing kreate.exe")
    parser.add_argument(
        "--search-dir",
        action="append",
        default=[],
        type=Path,
        help="Directory to search for runtime DLLs (can be specified multiple times)",
    )
    parser.add_argument(
        "--system-dir",
        type=Path,
        default=None,
        help="Windows System32 directory (defaults to $WINDIR/System32 if present)",
    )
    parser.add_argument(
        "--smoke-test",
        action="store_true",
        help="Run dist/kreate.exe --version with PATH stripped to System32/Windows only",
    )
    args = parser.parse_args()

    dist: Path = args.dist.resolve()
    if not dist.is_dir():
        print(f"error: dist directory does not exist: {dist}", file=sys.stderr)
        return 1

    system_dir = args.system_dir
    if system_dir is None:
        windir = os.environ.get("WINDIR") or os.environ.get("SYSTEMROOT")
        if windir:
            cand = Path(windir) / "System32"
            if cand.is_dir():
                system_dir = cand

    available = index_dlls(args.search_dir)
    system_dll_index = index_dlls([system_dir]) if system_dir is not None else {}

    queue: deque[Path] = deque()
    scanned: set[str] = set()
    bundled: list[str] = []
    missing: list[tuple[str, str]] = []

    for entry in sorted(dist.iterdir()):
        if entry.is_file() and entry.suffix.lower() in {".exe", ".dll"}:
            queue.append(entry)

    while queue:
        binary = queue.popleft()
        key = binary.name.lower()
        if key in scanned:
            continue
        scanned.add(key)

        for dep in parse_pe_imports(binary):
            dep_lower = dep.lower()
            if (dist / dep).exists() or any(p.name.lower() == dep_lower for p in dist.iterdir()):
                # Already in dist/; make sure its transitive imports are scanned too.
                if dep_lower not in scanned:
                    for p in dist.iterdir():
                        if p.name.lower() == dep_lower:
                            queue.append(p)
                            break
                continue

            src = available.get(dep_lower)
            if src is None and dep_lower in MSVC_RUNTIME_DLLS:
                src = system_dll_index.get(dep_lower)

            if src is not None:
                dst = dist / src.name
                shutil.copy2(src, dst)
                bundled.append(src.name)
                queue.append(dst)
                continue

            if is_system_dll(dep_lower, system_dll_index):
                continue

            missing.append((binary.name, dep))

    print(f"Bundled {len(bundled)} transitive DLL(s) into {dist}:")
    for name in sorted(bundled, key=str.lower):
        print(f"  + {name}")

    if missing:
        print("ERROR: Unresolved non-system Windows DLL dependencies:", file=sys.stderr)
        for parent, dep in sorted(set(missing)):
            print(f"  ! {parent} -> {dep}", file=sys.stderr)
        return 1

    print("All Windows PE runtime dependencies verified.")

    if args.smoke_test:
        exe = dist / "kreate.exe"
        windir = os.environ.get("WINDIR") or os.environ.get("SYSTEMROOT") or r"C:\Windows"
        env = {
            "SYSTEMROOT": os.environ.get("SYSTEMROOT", windir),
            "WINDIR": windir,
            "PATH": f"{windir}\\System32;{windir}",
        }
        res = subprocess.run([str(exe), "--version"], env=env, capture_output=True, text=True)
        if res.returncode != 0:
            print(
                f"ERROR: isolated-PATH loader smoke test failed (exit 0x{res.returncode & 0xFFFFFFFF:08X}):\n"
                f"stdout: {res.stdout}\nstderr: {res.stderr}",
                file=sys.stderr,
            )
            return 1
        print(f"Isolated-PATH loader smoke test OK: {res.stdout.strip()}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
