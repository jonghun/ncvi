# Windows 소스 빌드 및 패키징 가이드

> **일반 사용자 안내:** 포터블 `.zip` 압축 해제, SmartScreen 안내, Win32 세션 런처 사용법 및 문제 해결은 [Windows 사용자 가이드 (`USER_GUIDE.md`)](USER_GUIDE.md)와 [Windows 레퍼런스 매뉴얼 (`manual.html`)](manual.html)을 참고한다. 이 문서는 **소스 저장소 전용 개발·빌드 가이드**이며 바이너리 배포판에는 포함되지 않는다.

Windows용 `ncvi`(`x86_64-pc-windows-msvc`, Windows 10 1903 이상 / Windows 11)는 DirectX 12 GPU(가상머신·RDP·구형 GPU 환경에서는 WARP 소프트웨어 자동 폴백) 기반의 순수 GUI 실행 파일(`ncvi.exe`)로 빌드된다. 폴백 고정폭 폰트(`DejaVuSansMono.ttf`), 다중 해상도 Natural Earth 해안선(`assets/coastlines.bin`), UTF-8 코드 페이지 및 `PerMonitorV2` DPI 매니페스트(`packaging/windows/ncvi.manifest`)를 실행 파일에 내장하며, `vcpkg`의 NetCDF·HDF5 DLL과 MSVC CRT DLL을 포터블 `.zip` 배포판에 함께 패키징한다.

---

## 1. 사전 준비

- Visual Studio 2022 C++ 빌드 도구(**C++를 사용한 데스크톱 개발**, Windows SDK `rc.exe` 및 `dumpbin.exe` 포함)
- Rust 1.91 이상 (`rustup`, `x86_64-pc-windows-msvc`, Edition 2024)
- `vcpkg` (`netcdf-c:x64-windows`, `hdf5:x64-windows`)
- PowerShell 7 이상 (`pwsh`)
- Python 3 (`packaging/windows/ncvi.ico`, `ncvi-icon-32.rgba`, `assets/coastlines.bin` 재생성 시에만 필요)

---

## 2. 로컬 빌드·테스트·패키징 (`vcpkg`)

**x64 Native Tools Command Prompt for VS 2022**(또는 `vcvars64.bat` / `ilammy/msvc-dev-cmd`로 MSVC 환경이 초기화된 PowerShell)에서 실행한다.

```powershell
C:\vcpkg\vcpkg.exe install netcdf-c:x64-windows hdf5:x64-windows

$env:VCPKG_ROOT = "C:\vcpkg"
$env:NETCDF_DIR = "C:\vcpkg\installed\x64-windows"
$env:HDF5_DIR = "C:\vcpkg\installed\x64-windows"
$env:HDF5_USE_FILE_LOCKING = "FALSE"
$env:PATH = "$env:NETCDF_DIR\bin;$env:PATH"

cargo clippy --all-targets -- -D warnings
cargo test
pwsh -File scripts/package-windows.ps1
```

### `build.rs`와 `scripts/package-windows.ps1` 동작 요약

- `build.rs`는 Windows SDK의 `rc.exe`를 탐색해 아이콘(`packaging/windows/ncvi.ico`), 버전 정보, 매니페스트(`packaging/windows/ncvi.manifest`)를 `.res`로 컴파일한 뒤 `/MANIFEST:NO`와 함께 `ncvi.exe` 및 테스트 바이너리(`cargo:rustc-link-arg-bin`, `cargo:rustc-link-arg-tests`)에 링크한다. 덕분에 한글 경로 NetCDF 통합 테스트도 UTF-8 코드 페이지로 통과한다.
- `scripts/package-windows.ps1`은 `target\release\ncvi.exe`를 빌드한 뒤 `dumpbin /dependents`로 필요한 `vcpkg` DLL과 MSVC CRT DLL(`vcruntime140.dll`, `vcruntime140_1.dll`, `msvcp140.dll`)을 수집하고, **명시적 허용 목록(allowlist)**에 지정된 Windows 사용자 문서(`README.md`, `LICENSE`, `THIRD_PARTY_NOTICES`, `CITATION.cff`, `profiles/*`, `docs/windows/USER_GUIDE.md`, `docs/windows/manual.html`, `docs/windows/ko/*`, `docs/ko/*` — 내부 설계 문서, `BUILD.md`, macOS 문서 제외)만 담아 아래 산출물을 생성한다.
  - `dist\ncvi-<버전>-windows-x86_64.zip`
  - `dist\SHA256SUMS-windows.txt`

### Windows 독립 버전 지정 패키징

`Cargo.toml`을 수정하지 않고 Windows 전용 배포 버전을 지정하려면 다음 환경변수를 설정한다.

```powershell
$env:NCVI_BUILD_VERSION = "0.3.1"
pwsh -File scripts/package-windows.ps1
```

### 순수 Rust 빌드 (Zarr 전용)

`vcpkg`와 NetCDF C 라이브러리 없이 Zarr 백엔드·투영 엔진·GUI/Vim 코어만 테스트하려면 기본 피처를 끄고 `zarr-backend`만 선택한다.

```powershell
cargo test --no-default-features --features zarr-backend
```

---

## 3. GitHub Actions 자동 빌드·릴리스

`.github/workflows/package-windows.yml`은 `windows-latest` 러너에서 Clippy(`-D warnings`), 단위·통합 테스트, 포터블 `.zip` 패키징을 자동 실행한다.

- **수동 테스트 빌드:** GitHub **Actions → Package Windows Client → Run workflow** (`workflow_dispatch`, 선택적으로 `release_version` 입력 가능)
- **정식 Windows 릴리스:** `windows-v0.3.0` 형식의 태그를 푸시하면 `.zip` 압축 파일과 `SHA256SUMS-windows.txt`가 GitHub Release에 자동 첨부된다.
