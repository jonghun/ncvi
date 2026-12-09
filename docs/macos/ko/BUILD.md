# macOS 빌드 및 C 라이브러리 링크 가이드

> **일반 사용자 안내:** `.dmg` / `ncvi.app` 사용법과 실습 예제는 [macOS 사용자 가이드 (`USER_GUIDE.md`)](USER_GUIDE.md)와 [macOS 레퍼런스 매뉴얼 (`manual.html`)](manual.html)을 참고하세요. 이 문서는 **소스 저장소 전용 개발·빌드 가이드**이며 바이너리 배포판에는 포함되지 않습니다.

`ncvi`는 Metal 렌더링(`wgpu`), Zarr(v2/v3) 백엔드(`zarrs`), 지도 투영(`storage::proj`)을 모두 순수 Rust로 구현하고 있으며, NetCDF 파일을 읽을 때만 C 라이브러리(`libnetcdf`, `libhdf5`)와 링크한다. 외부 `libproj` 설치는 필요하지 않다.

## 1. 사전 준비

Rust 1.91 이상(Edition 2024)과 Homebrew의 `netcdf`, `hdf5`, `pkg-config` 패키지가 필요하다.

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

brew install netcdf hdf5 pkg-config
```

Apple Silicon(`aarch64-apple-darwin`)에서는 기본 설치 경로가 `/opt/homebrew/opt/netcdf`와 `/opt/homebrew/opt/hdf5`다.

## 2. 빌드 방식

### Homebrew 동적 링크 (일반 개발용)

Cargo는 의존 크레이트(`netcdf-sys`)의 빌드 스크립트를 `ncvi/build.rs`보다 먼저 실행한다. 따라서 `netcdf-sys`가 Homebrew 경로를 일관되게 찾도록 `scripts/macos-env.sh`를 먼저 읽어 들인 뒤 빌드한다.

```bash
source scripts/macos-env.sh
cargo test
cargo build --release
./target/release/ncvi --demo
```

`build.rs`가 최종 바이너리에 라이브러리 경로(`-Wl,-rpath`)를 기록하므로, 빌드된 실행 파일은 별도의 `DYLD_LIBRARY_PATH` 설정 없이 바로 실행된다. 또한 프로세스가 시작될 때 `HDF5_USE_FILE_LOCKING` 환경변수가 비어 있으면 기본값 `FALSE`를 설정하므로, 셸 환경변수가 주입되지 않는 Finder 실행이나 NFS·SMB 네트워크 볼륨(`/Volumes/...`)에서도 HDF5 파일 잠금 오류가 발생하지 않는다.

### 단일 바이너리 정적 링크 (`netcdf-static`, 배포·이식용)

설치된 Homebrew나 Conda 라이브러리에 의존하지 않는 독립 실행 파일을 만들려면 `cmake`를 설치한 뒤 `netcdf-static` 피처를 켠다.

```bash
brew install cmake
cargo build --release --features netcdf-static
```

첫 빌드에서 `netcdf-c`와 `hdf5`를 소스로부터 컴파일하므로 시간이 걸리지만, 생성된 바이너리는 외부 `libnetcdf.dylib`가 없는 다른 macOS 환경에서도 단독으로 동작한다.

### 순수 Rust 빌드 (Zarr 전용)

NetCDF C 라이브러리 없이 Zarr 백엔드와 GPU·Vim 코어만 빌드하고 시험할 때는 기본 피처를 끄고 `zarr-backend`만 선택한다.

```bash
cargo test --no-default-features --features zarr-backend
```

## 3. 링크 관련 주의사항

- **Homebrew와 Conda 라이브러리 혼용:** Conda(`CONDA_PREFIX`)가 활성화된 셸에서 Homebrew의 `libnetcdf`와 Conda의 `libhdf5`가 섞여 링크되면 실행 시점에 `H5check_version` 충돌로 종료될 수 있다. 빌드 전에 `conda deactivate` 후 `source scripts/macos-env.sh`를 실행해 단일 경로로 통일한다. 두 경로가 섞이면 `build.rs`가 경고를 출력한다.
- **시스템 `pkg-config --static` 대신 `netcdf-static` 피처 사용:** Homebrew `netcdf 4.10.x`에 포함된 `netcdf.pc`의 `Libs.private` 항목에는 치환되지 않은 CMake 타깃 이름(`-lHDF5::HDF5` 등)이 남아 있어 시스템 정적 링크가 실패한다. 정적 빌드가 필요할 때는 위의 `--features netcdf-static` 방식을 사용한다.

## 4. `ncvi.app` 번들 및 배포 아카이브 생성

`scripts/package-macos.sh`를 실행하면 외부 Homebrew 경로 의존성이 제거된 독립 실행형 `ncvi.app` 번들과 `.tar.gz`·`.dmg` 배포 파일이 `dist/` 아래에 생성된다.

```bash
./scripts/package-macos.sh            # NetCDF/HDF5 dylib을 Contents/Frameworks에 내장
./scripts/package-macos.sh --static   # CMake 기반 단일 정적 바이너리로 번들 생성
```

`ncvi.app`을 `/Applications`로 옮긴 뒤 터미널에서도 `ncvi` 명령을 바로 쓰려면 아래와 같이 심볼릭 링크만 걸면 된다(심볼릭 링크를 거쳐도 번들 내부 `Frameworks`와 샘플 `profiles` 경로가 자동으로 해석된다).

```bash
ln -sf /Applications/ncvi.app/Contents/MacOS/ncvi ~/.local/bin/ncvi
```
