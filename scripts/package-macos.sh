#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export COPYFILE_DISABLE=1

STATIC_MODE=0
if [[ "${1:-}" == "--static" ]]; then
  STATIC_MODE=1
elif [[ $# -gt 0 ]]; then
  echo "Usage: $0 [--static]" >&2
  exit 1
fi

if [[ -n "${NCVI_BUILD_VERSION:-}" ]]; then
  VERSION="${NCVI_BUILD_VERSION}"
else
  VERSION="$(python3 -c '
import re, pathlib
txt = pathlib.Path("Cargo.toml").read_text(encoding="utf-8")
m = re.search(r"^version\s*=\s*\"([^\"]+)\"", txt, re.M)
assert m, "version not found in Cargo.toml"
print(m.group(1))
')"
fi

RAW_ARCH="$(uname -m)"
case "${RAW_ARCH}" in
  arm64|aarch64) ARCH="arm64" ;;
  x86_64)        ARCH="x86_64" ;;
  *)             ARCH="${RAW_ARCH}" ;;
esac

PKG_NAME="ncvi-${VERSION}-macos-${ARCH}"
DIST_DIR="${ROOT_DIR}/dist"
STAGE_DIR="${DIST_DIR}/${PKG_NAME}"
APP_DIR="${STAGE_DIR}/ncvi.app"
DMG_STAGE="${DIST_DIR}/.dmg-stage-${PKG_NAME}"

echo "[package] Building ncvi ${VERSION} (${ARCH}, static=${STATIC_MODE})..." >&2
if [[ "${STATIC_MODE}" -eq 1 ]]; then
  cargo build --release --features netcdf-static --bin ncvi
else
  # shellcheck disable=SC1091
  source "${ROOT_DIR}/scripts/macos-env.sh"
  cargo build --release --bin ncvi
fi

rm -rf "${STAGE_DIR}" "${DMG_STAGE}" \
  "${DIST_DIR}/${PKG_NAME}.tar.gz" \
  "${DIST_DIR}/${PKG_NAME}.dmg"

mkdir -p \
  "${APP_DIR}/Contents/MacOS" \
  "${APP_DIR}/Contents/Resources/profiles" \
  "${STAGE_DIR}/bin" \
  "${STAGE_DIR}/profiles" \
  "${STAGE_DIR}/docs/macos/ko" \
  "${STAGE_DIR}/docs/ko"

sed "s/@VERSION@/${VERSION}/g" "${ROOT_DIR}/packaging/macos/Info.plist" \
  > "${APP_DIR}/Contents/Info.plist"
/usr/bin/plutil -lint -s "${APP_DIR}/Contents/Info.plist"

echo "[package] Generating AppIcon.icns..." >&2
python3 "${ROOT_DIR}/scripts/generate_icons.py" \
  "${APP_DIR}/Contents/Resources/AppIcon.icns"

cp "${ROOT_DIR}/target/release/ncvi" "${APP_DIR}/Contents/MacOS/ncvi"
chmod 755 "${APP_DIR}/Contents/MacOS/ncvi"

cp "${ROOT_DIR}/profiles/era5.toml" "${APP_DIR}/Contents/Resources/profiles/"
cp "${ROOT_DIR}/profiles/cmip6.toml" "${APP_DIR}/Contents/Resources/profiles/"
cp "${ROOT_DIR}/LICENSE" "${APP_DIR}/Contents/Resources/"
cp "${ROOT_DIR}/THIRD_PARTY_NOTICES" "${APP_DIR}/Contents/Resources/"

cat > "${APP_DIR}/Contents/Resources/Credits.rtf" <<'RTF'
{\rtf1\ansi\ansicpg1252\cocoartf2761
{\fonttbl\f0\fnil\fcharset0 HelveticaNeue;}
\pard\qc\f0\fs23
NetCDF Visualizer \uc0\u8212  native macOS Metal GPU interactive visualizer and Unix CLI tool for NetCDF-3/4 and Zarr (v2/v3) meteorological and climate datasets.\par\par
Author: Jonghun Jin <jonghunjin@gmail.com>\par
{\field{\*\fldinst{HYPERLINK "https://github.com/jonghun/ncvi"}}{\fldrslt https://github.com/jonghun/ncvi}}\par\par
\fs21
Backends: Apple Metal (wgpu) \uc0\u183  Unidata NetCDF-C / HDF5 \u183  Zarr (zarrs)\par\par
License: GNU General Public License v3.0 only (GPL-3.0-only)\par
This is free software: you are free to change and redistribute it under GPL-3.0-only. There is NO WARRANTY, to the extent permitted by law.\par
See bundled LICENSE and THIRD_PARTY_NOTICES, or run :help in ncvi.\par
}
RTF

if [[ "${STATIC_MODE}" -eq 0 ]]; then
  echo "[package] Bundling non-system dylibs into ncvi.app/Contents/Frameworks..." >&2
  mkdir -p "${APP_DIR}/Contents/Frameworks"
  python3 - "${APP_DIR}/Contents/MacOS/ncvi" "${APP_DIR}/Contents/Frameworks" <<'PY'
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

main_bin = Path(sys.argv[1]).resolve()
fw_dir = Path(sys.argv[2]).resolve()

SYSTEM_PREFIXES = ("/usr/lib/", "/System/Library/")

def otool_deps(binary: Path) -> list[str]:
    out = subprocess.check_output(["/usr/bin/otool", "-L", str(binary)], text=True)
    lines = out.splitlines()[1:]
    deps = []
    for line in lines:
        dep = line.strip().split(" (", 1)[0]
        if dep:
            deps.append(dep)
    return deps

def otool_rpaths(binary: Path) -> list[str]:
    out = subprocess.check_output(["/usr/bin/otool", "-l", str(binary)], text=True)
    rpaths = []
    lines = out.splitlines()
    for idx, line in enumerate(lines):
        if "cmd LC_RPATH" in line:
            for sub in lines[idx : idx + 6]:
                m = re.search(r"path\s+(.+?)\s+\(offset", sub)
                if m:
                    rpaths.append(m.group(1))
                    break
    return rpaths

def is_system(dep: str) -> bool:
    return dep.startswith(SYSTEM_PREFIXES)

seed_rpaths = [Path(p) for p in otool_rpaths(main_bin) if p.startswith("/")]

def resolve_dep_path(dep: str, requester: Path, extra_dirs: list[Path]) -> Path:
    if dep.startswith("/"):
        p = Path(dep)
        if p.exists():
            return p.resolve()
    if dep.startswith("@rpath/"):
        name = dep[len("@rpath/"):]
        for d in [requester.parent, *extra_dirs, *seed_rpaths]:
            cand = d / name
            if cand.exists():
                return cand.resolve()
    if dep.startswith("@loader_path/"):
        rel = dep[len("@loader_path/"):]
        cand = (requester.parent / rel)
        if cand.exists():
            return cand.resolve()
    raise RuntimeError(f"Cannot resolve non-system dependency '{dep}' needed by {requester}")

# 1. Discover transitive closure of non-system dylibs keyed by canonical realpath
bundled_by_real: dict[Path, Path] = {}
dep_to_bundled_name: dict[str, str] = {}
queue: list[Path] = [main_bin]
seen_sources: set[Path] = set()

while queue:
    cur = queue.pop(0)
    cur_rpaths = [Path(p) for p in otool_rpaths(cur) if p.startswith("/")]
    self_install_names = set()
    if cur != main_bin:
        id_out = subprocess.check_output(["/usr/bin/otool", "-D", str(cur)], text=True).splitlines()
        if len(id_out) >= 2:
            self_install_names.add(id_out[1].strip())

    for dep in otool_deps(cur):
        if is_system(dep) or dep in self_install_names:
            continue
        real_src = resolve_dep_path(dep, cur, cur_rpaths)
        if real_src not in bundled_by_real:
            # Name the bundled dylib after the first requested SONAME (e.g. libhdf5.320.dylib)
            soname = Path(dep).name
            dst = fw_dir / soname
            shutil.copy2(real_src, dst)
            os.chmod(dst, 0o755)
            bundled_by_real[real_src] = dst
        dep_to_bundled_name[dep] = bundled_by_real[real_src].name
        if real_src not in seen_sources:
            seen_sources.add(real_src)
            queue.append(real_src)

def run_int(args: list[str]) -> None:
    res = subprocess.run(
        ["/usr/bin/install_name_tool", *args],
        capture_output=True,
        text=True,
    )
    if res.returncode != 0:
        raise RuntimeError(f"install_name_tool {' '.join(args)} failed:\n{res.stderr}")

# 2. Rewrite install names and strip build-machine LC_RPATHs
bundled_files = sorted(bundled_by_real.values(), key=lambda p: p.name)
for dylib in bundled_files:
    name = dylib.name
    run_int(["-id", f"@rpath/{name}", str(dylib)])
    for dep in otool_deps(dylib):
        if is_system(dep) or dep == f"@rpath/{name}":
            continue
        target_name = dep_to_bundled_name.get(dep)
        if target_name is None:
            # Self LC_ID_DYLIB line before/after -id change
            if Path(dep).name == name:
                continue
            raise RuntimeError(f"Unmapped dylib dependency '{dep}' inside {dylib}")
        if target_name != name:
            run_int(["-change", dep, f"@loader_path/{target_name}", str(dylib)])
    for rp in otool_rpaths(dylib):
        run_int(["-delete_rpath", rp, str(dylib)])

for dep in otool_deps(main_bin):
    if is_system(dep):
        continue
    target_name = dep_to_bundled_name.get(dep)
    assert target_name is not None, f"Unbundled dependency {dep} on {main_bin}"
    run_int(["-change", dep, f"@rpath/{target_name}", str(main_bin)])

for rp in otool_rpaths(main_bin):
    run_int(["-delete_rpath", rp, str(main_bin)])
run_int(["-add_rpath", "@executable_path/../Frameworks", str(main_bin)])

# 3. Verify zero external/Homebrew/Conda paths remain
for target in [main_bin, *bundled_files]:
    for dep in otool_deps(target):
        if is_system(dep):
            continue
        assert dep.startswith(("@rpath/", "@loader_path/", "@executable_path/")), (
            f"Leaked absolute path '{dep}' in {target}"
        )
    for rp in otool_rpaths(target):
        assert rp.startswith(("@executable_path", "@loader_path")), (
            f"Leaked build-machine LC_RPATH '{rp}' in {target}"
        )

print(
    f"[package] Bundled and relinked {len(bundled_files)} dylibs: "
    f"{', '.join(p.name for p in bundled_files)}",
    file=sys.stderr,
)
PY
fi

echo "[package] Ad-hoc signing ncvi.app..." >&2
if [[ -d "${APP_DIR}/Contents/Frameworks" ]]; then
  for dylib in "${APP_DIR}/Contents/Frameworks/"*.dylib; do
    [[ -e "${dylib}" ]] || continue
    /usr/bin/codesign --force --sign - --timestamp=none "${dylib}"
  done
fi
/usr/bin/codesign --force --sign - --timestamp=none "${APP_DIR}/Contents/MacOS/ncvi"
/usr/bin/codesign --force --deep --sign - --timestamp=none "${APP_DIR}"
/usr/bin/codesign --verify --deep --strict "${APP_DIR}"

ln -s ../ncvi.app/Contents/MacOS/ncvi "${STAGE_DIR}/bin/ncvi"

# Populate top-level distribution documentation & sample profiles (strict end-user allowlist; excludes internal design docs, BUILD.md, and Windows docs)
cp "${ROOT_DIR}/README.md" "${STAGE_DIR}/"
cp "${ROOT_DIR}/LICENSE" "${STAGE_DIR}/"
cp "${ROOT_DIR}/THIRD_PARTY_NOTICES" "${STAGE_DIR}/"
cp "${ROOT_DIR}/CITATION.cff" "${STAGE_DIR}/"

cp "${ROOT_DIR}/profiles/README.md" "${STAGE_DIR}/profiles/"
cp "${ROOT_DIR}/profiles/era5.toml" "${STAGE_DIR}/profiles/"
cp "${ROOT_DIR}/profiles/cmip6.toml" "${STAGE_DIR}/profiles/"

cp "${ROOT_DIR}/docs/macos/USER_GUIDE.md" "${STAGE_DIR}/docs/macos/"
cp "${ROOT_DIR}/docs/macos/manual.html" "${STAGE_DIR}/docs/macos/"
cp "${ROOT_DIR}/docs/macos/ko/USER_GUIDE.md" "${STAGE_DIR}/docs/macos/ko/"
cp "${ROOT_DIR}/docs/macos/ko/manual.html" "${STAGE_DIR}/docs/macos/ko/"

cp "${ROOT_DIR}/docs/ko/README.md" "${STAGE_DIR}/docs/ko/"
cp "${ROOT_DIR}/docs/ko/PROFILES.md" "${STAGE_DIR}/docs/ko/"

echo "[package] Creating ${PKG_NAME}.tar.gz..." >&2
(
  cd "${DIST_DIR}"
  /usr/bin/tar -czf "${PKG_NAME}.tar.gz" "${PKG_NAME}"
)

echo "[package] Creating ${PKG_NAME}.dmg..." >&2
mkdir -p "${DMG_STAGE}"
cp -R "${APP_DIR}" "${DMG_STAGE}/ncvi.app"
ln -s /Applications "${DMG_STAGE}/Applications"
cp "${STAGE_DIR}/README.md" "${DMG_STAGE}/"
cp "${STAGE_DIR}/LICENSE" "${DMG_STAGE}/"
cp "${STAGE_DIR}/THIRD_PARTY_NOTICES" "${DMG_STAGE}/"
cp -R "${STAGE_DIR}/docs" "${DMG_STAGE}/docs"
cp -R "${STAGE_DIR}/profiles" "${DMG_STAGE}/profiles"

/usr/bin/hdiutil create \
  -volname "ncvi ${VERSION}" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  "${DIST_DIR}/${PKG_NAME}.dmg" >/dev/null
rm -rf "${DMG_STAGE}"

(
  cd "${DIST_DIR}"
  /usr/bin/shasum -a 256 "${PKG_NAME}.tar.gz" "${PKG_NAME}.dmg" > SHA256SUMS-macos.txt
)

echo "[package] Done. Artifacts in ${DIST_DIR}:" >&2
ls -lh "${DIST_DIR}/${PKG_NAME}.tar.gz" "${DIST_DIR}/${PKG_NAME}.dmg" "${DIST_DIR}/SHA256SUMS-macos.txt" >&2
cat "${DIST_DIR}/SHA256SUMS-macos.txt" >&2
