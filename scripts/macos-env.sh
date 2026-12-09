#!/usr/bin/env bash
# Usage: source scripts/macos-env.sh

if ! command -v brew >/dev/null 2>&1; then
  echo "[ncvi] Homebrew not found. Install Homebrew or build with: cargo build --features netcdf-static" >&2
  return 1 2>/dev/null || exit 1
fi

NC_PREFIX="$(brew --prefix netcdf 2>/dev/null)"
H5_PREFIX="$(brew --prefix hdf5 2>/dev/null)"

if [[ -z "${NC_PREFIX}" || ! -d "${NC_PREFIX}" ]]; then
  echo "[ncvi] Homebrew netcdf not installed. Run: brew install netcdf hdf5" >&2
  return 1 2>/dev/null || exit 1
fi

export NETCDF_DIR="${NC_PREFIX}"
export HDF5_DIR="${H5_PREFIX}"
export PKG_CONFIG_PATH="${NC_PREFIX}/lib/pkgconfig:${H5_PREFIX}/lib/pkgconfig${PKG_CONFIG_PATH:+:${PKG_CONFIG_PATH}}"
export DYLD_FALLBACK_LIBRARY_PATH="${NC_PREFIX}/lib:${H5_PREFIX}/lib${DYLD_FALLBACK_LIBRARY_PATH:+:${DYLD_FALLBACK_LIBRARY_PATH}}"
export HDF5_USE_FILE_LOCKING="${HDF5_USE_FILE_LOCKING:-FALSE}"

echo "[ncvi] Configured macOS NetCDF build environment:" >&2
echo "  NETCDF_DIR=${NETCDF_DIR}" >&2
echo "  HDF5_DIR=${HDF5_DIR}" >&2
echo "  PKG_CONFIG_PATH=${PKG_CONFIG_PATH}" >&2
echo "  HDF5_USE_FILE_LOCKING=${HDF5_USE_FILE_LOCKING}" >&2
