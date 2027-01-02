#!/bin/sh
# Checks the whole workspace's code for Windows (clippy with -D warnings, tests included) on a Mac or Linux
# computer, without a Windows toolchain. It compiles and links nothing for real: CI builds and runs it on Windows.
#
# Rust's own library is checked from its source (the rust-src component; Homebrew's Rust has it), which takes an
# unstable cargo option. The C and C++ in dependencies needs Microsoft's headers, so a stand-in compiler (and
# cmake) leaves empty files in its place.
set -eu
cd "$(dirname "$0")/.."
target=x86_64-pc-windows-msvc
if [ ! -d "$(rustc --print sysroot)/lib/rustlib/src/rust/library" ]; then
    echo "Rust's source is missing: rustup component add rust-src" >&2
    exit 2
fi
out="$PWD/target/check-windows"
mkdir -p "$out"
cat > "$out/no-cc" <<'PY'
#!/usr/bin/env python3
import re, sys
args = sys.argv[1:]
if "-E" in args:
    print("clang")  # cc-rs asks which compiler this is
outputs = [args[i + 1] for i, a in enumerate(args[:-1]) if a == "-o"]
for a in args:
    if m := re.match(r"[-/](?:Fo|out:)(.+)", a, re.I):
        outputs.append(m[1])
    elif a.endswith((".lib", ".a")) and not a.startswith("-"):
        outputs.append(a)
for path in outputs:
    open(path, "ab").close()
PY
cat > "$out/no-cmake" <<'PY'
#!/usr/bin/env python3
import os, sys
for a in sys.argv[1:]:
    if a.startswith("-DCMAKE_INSTALL_PREFIX="):
        # what sdl3-sys looks for after the build
        os.makedirs(a.split("=", 1)[1] + "/cmake", exist_ok=True)
        open(a.split("=", 1)[1] + "/cmake/SDL3Config.cmake", "a").close()
PY
chmod +x "$out/no-cc" "$out/no-cmake"
export RUSTC_BOOTSTRAP=1 CARGO_TARGET_DIR="$out"
export CC_x86_64_pc_windows_msvc="$out/no-cc" CXX_x86_64_pc_windows_msvc="$out/no-cc" AR_x86_64_pc_windows_msvc="$out/no-cc"
export CMAKE_x86_64_pc_windows_msvc="$out/no-cmake" CMAKE_GENERATOR_x86_64_pc_windows_msvc=Ninja
exec cargo clippy --workspace --all-targets --locked -Zbuild-std --target "$target" -- -D warnings
