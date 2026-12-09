# ncvi (NetCDF Visualizer)

`ncvi`는 Vim 스타일 인터페이스와 GrADS식 명령 체계를 결합해 키보드만으로 운용하는 대화형 NetCDF 시각화 도구이다. macOS와 Windows에서 네이티브 앱으로 가볍게 열리며, 다차원 격자와 비정형 지점 자료를 빠르게 탐색할 수 있다(Zarr 형식도 지원).

## 배경과 설계

기상/기후 자료를 다루다 보면 분석 코드를 짜기 전에 파일을 열어 눈으로 확인해야 할 때가 많다. 자료의 공간영역과 시간축이 의도한 대로인지, 강수량 패턴이 어떻게 나타나는지, 전선을 가로지르는 연직 구조가 어떻게 생겼는지 살피는 일이다. 이때 필요한 도구는 텍스트 파일에서 `vi`와 `awk`가 맡는 역할과 비슷하다. 지체 없이 열리고, 손에 익은 키 조작과 짧은 명령만으로 원하는 시공간을 훑으며 간단한 계산까지 곧장 확인할 수 있어야 한다.

오랫동안 널리 사용되고 있는 `ncview`는 가볍고 빠르지만 macOS에서는 X11(XQuartz)을 거쳐야 하고, Windows에서는 WSL이나 별도 X11 서버가 필요하다. 게다가 풍속이나 편차 같은 간단한 유도 물리량만 보려 해도 임시 파일을 먼저 만들어야 한다. 가볍고 빠른 분석 기능을 제공하는 GrADS는 현재 개발이 중단되었고, 라이브러리 의존성 때문에 기존 레거시 코드를 활용하기도 쉽지 않다. Python 기반으로 제공되는 풍부한 라이브러리(`xarray`, `matplotlib`, `iris` 등)를 쓰면 자유롭게 계산하고 그릴 수 있지만, 파일 하나를 확인하려고 스크립트를 작성하면서 탐색의 호흡이 끊긴다. `ncvi`는 이 도구들 사이의 빈자리를 메운다. 키보드만으로 운용하는 Vim 스타일 인터페이스에, 이제는 업데이트되지 않는 GrADS의 명령 기반 분석 방식을 일부 가져와서 가볍고 빠르게 netCDF에 담긴 데이터를 탐색할 수 있게 하였다. 좀 더 거창하게 말하자면, 하나의 도구가 한 가지 일을 잘하게 만들고 숨은 동작 없이 다른 도구와 깔끔하게 이어지는 Unix 설계 철학을 따르고자 하였다 (명령어 파이프라인).

수십 GB 이상의 다차원 자료를 지연 없이 열려면 전체 데이터를 메모리에 올리지 않아야 한다. `ncvi`는 시작할 때 메타데이터와 차원 정보, 그리고 현재 보여줄 데이터(슬라이스)만 읽는다. 컬러맵 변환이나 값 범위 조정처럼 시각화가 변경되는 시점에서도 디스크 I/O를 최소화하도록 하였으며, 해안선 표출을 위한 데이터도 내장하였다. 변수 간 연산이나 풍속 함수(`hypot(u10, v10)`) 같은 수식은 현재 슬라이스 위에서 바로 평가하고, 수천 타임스텝에 걸친 평균이나 아노말리는 슬라이스를 한 장씩 흘려보내는 알고리즘으로 계산해 파일이 커져도 메모리 사용량이 늘어나지 않게 한다.

`ncvi`에서 키보드로 다차원 자료를 다루어 보면 '영역을 고르는 일'과 '화면을 잘라내는 일'을 구분해야 할 이유가 분명해진다. 많은 뷰어에서는 눈으로 보여지는 영역을 결정하는 목적에 한정되지만, 분석하는 사람 입장에서는 선택한 영역의 통계만 확인하고 싶을 수도 있고, 전체 기압계 맥락을 둔 채 그 영역의 평균 시계열만 뽑고 싶을 수도 있다. `ncvi`는 이 작업을 유연하게 처리하기 위하여 데이터의 기본 단위를 사각 구획(픽셀 또는 격자)이 아니라 좌표를 가진 지점들의 서브셋 데이터로서 다루고, 지점 집합을 고르는 명령(`:sel`, `:isel`, `v` 등)과 그 집합에 작용하는 동작(`:zoom`, `:i @sel`, `:ts` 등)을 분리했다. 이를 통해서 정형 격자 뿐만 아니라 비정형 격자 자료와 비격자 자료(e.g. 지점 관측, 포인트 클라우드 또는 메시 형태)로 쉽게 확장될 수 있는 기틀을 마련하였다.

현업에서 배포되는 NetCDF 파일들이 CF 규약을 온전히 따르지 않는다는 점도 설계의 중요한 전제다. 소프트웨어가 인지할 수 없는 변수명으로 차원이 정의되어 있거나 결측값 정의가 누락되어 있거나 도법(projection) 정보와 실제 격자 좌표가 어긋난 파일이 흔하다. 이런 불일치를 프로그램이 임의로 추측해 덮으면 그럴듯하지만 틀린 그림을 그리게 되고, 반대로 열 때마다 원본 파일을 고치는 일은 번거롭고 위험하다. 그래서 `ncvi`는 원본 파일을 변경하지 않으면서, 빠지거나 잘못된 메타데이터를 사용자가 직접 진단하고 조정할 수 있는 TOML 보조 디스크립터 기능을 제공한다 (experimental 기능).

`ncvi`는 이미 검증된 도구들을 대체하지는 않는다. vi/vim, GrADS와 같은 고전적인 도구와 CLI에 익숙한 사용자가 눈으로 훑어보기 편하게 돕는 도구이다. 발표용 또는 출판용 그림은 Matplotlib/cartopy가, 수많은 파일에 대해 동일한 연산을 적용하거나 변환하는 작업은 CDO와 NCO가 잘한다. `ncvi`의 역할은 데이터를 빠르게 살피며 문제 지점과 관심 영역(슬라이스, 시계열, 단면 등)을 찾아내서 다른 도구에서 이용할 수 있게 CSV나 NetCDF 파일로 내보내는데 까지이다. MacOS 배포판에서는 Unix 파이프 스타일의 연결 작업으로 확장할 수 있는 방향으로 설계하였다(vim에서의 방식 차용).

## 어떤 사용자에게 맞을까

NetCDF 생태계에는 현재 관리되고 있는 검증된 도구들이 이미 존재한다. NetCDF, GRIB 등 여러 파일 형식과 지도 투영법을 지원하고, 학습 없이 직관적으로 마우스 조작이 가능한 **Panoply**가 대표적이다. Python을 기반으로 하되 그림 한 장씩 코드를 작성하지 않고 GUI로도 살피고 싶다면 **`ncvue`**를 선택할 수 있다. GIS 도구에 익숙하다면 **QGIS**, 3D 볼륨 형식 데이터의 가시화에는 **ParaView**와 **VAPOR**가 자리잡고 있다.

`ncvi`는 이 도구들을 대신하려는 만능 도구가 아니다. 대신 다음과 같은 작업 방식이 익숙한 사용자에게 잘 맞는다.

- 수시로 NetCDF(또는 Zarr) 파일을 열어 확인해야 해서, X11/JVM/Python 의존성 없이 macOS와 Windows에서 곧바로 켜지는 네이티브 앱을 찾는 경우
- 마우스로 메뉴와 대화상자를 오가기보다 `vi`, `awk`처럼 키보드와 명령줄로 데이터를 다루는 편이 손에 익은 경우
- 단순한 2차원 지도를 보기를 넘어 간단한 진단변수, 영역 통계, 연직 단면, 시계열까지 작업 흐름을 끊지 않고 한 자리에서 확인하고 싶은 경우
- 메타데이터가 조금씩 어긋난 모델 자료를 자주 다루며, 소프트웨어가 임의로 추측해 보여주기보다 불일치를 분명히 짚어 주길 원하는 경우

아직 `0.3` 버전인 만큼 계획 대비 구현 범위를 현재 좁혀 두고 있다. 그러나 위에서 열거한 스타일이 맞지 않는다면 기능을 떠나서 기존 도구들이 훨씬 나은 선택이다. 반대라면 `ncvi`가 그 자리에 어울린다.

## 설치, 빌드 및 실행

### macOS (Apple Silicon)

macOS 배포판(`ncvi-<버전>-macos-arm64.dmg` 또는 `.tar.gz`)은 필요한 NetCDF·HDF5 라이브러리가 `ncvi.app` 내부에 모두 포함되어 있어 Homebrew나 Conda 없이 바로 실행된다.

- **앱 번들 설치:** `.dmg`를 열어 `ncvi.app`을 `/Applications` 폴더로 옮긴다. 초기 배포판에는 코드 서명이 없으므로 처음 열 때 Gatekeeper 확인이 뜨면 우클릭 → **열기**를 누르거나 터미널에서 `xattr -dr com.apple.quarantine /Applications/ncvi.app`을 실행한다.
- **터미널 CLI 연결 (선택):** 앱 내부 실행 파일에 심볼릭 링크를 걸어 두면 터미널 어디서나 `ncvi` 명령을 바로 쓸 수 있다(내장 프레임워크와 샘플 프로필 경로도 링크를 통해 자동 인식된다).
  ```bash
  ln -sf /Applications/ncvi.app/Contents/MacOS/ncvi ~/.local/bin/ncvi
  ncvi -p era5 era5_inst_198007.nc
  ncvi --demo
  ```
- **소스에서 빌드:** 직접 빌드할 때는 Rust 1.91 이상과 Homebrew의 `netcdf`, `hdf5`, `pkg-config`가 필요하다(지도 투영과 Zarr v2/v3 백엔드는 순수 Rust로 구현되어 `libproj` 설치가 불필요하다).
  ```bash
  brew install netcdf hdf5 pkg-config
  source scripts/macos-env.sh
  cargo build --release
  ```
  `--features netcdf-static` 정적 빌드와 `.app`/`.dmg` 패키징 절차는 [macOS 빌드 가이드 (`../macos/ko/BUILD.md`)](../macos/ko/BUILD.md)를 참고한다.

### Windows (`x86_64`)

Windows 에디션(`x86_64-pc-windows-msvc`)은 라이브러리와 고정폭 폰트를 포함한 무설치 압축 파일(`ncvi-<버전>-windows-x86_64.zip`)로 배포된다. Conda, WSL, X11 서버나 별도의 Visual C++ 런타임 설치 없이 압축 해제만으로 즉시 실행할 수 있다.

- **세션 런처 실행:** 압축을 푼 뒤 `ncvi.exe`를 더블클릭하면 Win32 네이티브 런처 창이 열린다. `.nc`/`.nc4`/`.toml` 파일이나 `.zarr` 폴더를 선택하고 메타데이터를 미리 보거나 진단 TOML을 생성할 수 있으며, 초기 명령란에 Ex 파이프라인(`sel lon=124..132 lat=33..40 | zoom | ts`)이나 macOS CLI 플래그(`-p era5 -v t2m -z 500`)를 바로 입력해 실행할 수 있다.
- **탐색기에서 바로 열기:** 탐색기에서 `.nc`/`.nc4`/`.toml` 파일을 **연결 프로그램**으로 더블클릭하거나 `ncvi.exe` 위로 끌어다 놓으면 런처를 거치지 않고 즉시 지도 화면이 열린다.
- **실행 중 재열기 및 저장:** `ncvi` 창 안에서 `Ctrl+O` 또는 `:open`을 입력하면 런처를 다시 열어 세션을 교체할 수 있고, 경로 없이 `:w`만 실행하면 Windows 파일 저장 대화상자가 열린다.
- **SmartScreen 경고 안내:** 초기 배포판에는 코드 서명이 없으므로 첫 실행 시 *"Windows의 PC 보호"* 창이 나타날 수 있다. **추가 정보 → 실행**을 누르거나 압축 해제 전 PowerShell에서 `Unblock-File .\ncvi-*-windows-x86_64.zip`을 실행한다.
- **상세 사용법:** [Windows 사용자 가이드 (`../windows/ko/USER_GUIDE.md`)](../windows/ko/USER_GUIDE.md)와 [Windows 레퍼런스 매뉴얼 (`../windows/ko/manual.html`)](../windows/ko/manual.html)을 참고한다.

어느 OS에서나 창 안에서는 `:h`로 도움말을 열 수 있고, `:q`(또는 Normal 모드에서 `q`)로 종료한다.

## 문서

### 사용자 문서 (배포판 포함)

- **macOS:** [macOS 사용자 가이드 (`../macos/ko/USER_GUIDE.md`)](../macos/ko/USER_GUIDE.md) · [macOS 레퍼런스 매뉴얼 (`../macos/ko/manual.html`)](../macos/ko/manual.html)
- **Windows:** [Windows 사용자 가이드 (`../windows/ko/USER_GUIDE.md`)](../windows/ko/USER_GUIDE.md) · [Windows 레퍼런스 매뉴얼 (`../windows/ko/manual.html`)](../windows/ko/manual.html)
- **프로필 및 오버레이:** [TOML 디스크립터 및 프로필 가이드 (`PROFILES.md`)](PROFILES.md) — *(Experimental)* 샘플 프로필(`era5`, `cmip6`)과 비표준 NetCDF 무수정 매핑 안내
- **English Documentation:** [영문 기본 문서 (`../../README.md`)](../../README.md)

### 소스 빌드 가이드 (소스 저장소 전용, 배포판 미포함)

- [macOS 빌드 가이드 (`../macos/ko/BUILD.md`)](../macos/ko/BUILD.md) — 동적·정적 링크 구성 및 `.app`/`.dmg` 패키징
- [Windows 빌드 가이드 (`../windows/ko/BUILD.md`)](../windows/ko/BUILD.md) — MSVC·`vcpkg` 소스 빌드·테스트 및 포터블 `.zip` 패키징

## 라이선스

Copyright (C) 2026 Jonghun Jin <jonghunjin@gmail.com>

`ncvi`는 GNU General Public License v3.0 단독 버전(`GPL-3.0-only`)으로 배포된다. 전문은 [LICENSE](../../LICENSE)에 있으며, 링크되는 제3자 오픈소스 라이브러리(`libnetcdf`, `libhdf5` 등)의 저작권 고지는 [THIRD_PARTY_NOTICES](../../THIRD_PARTY_NOTICES)에 수록되어 있다. 바이너리 배포판에 대응하는 전체 소스코드와 빌드·패키징 스크립트는 <https://github.com/jonghun/ncvi>의 해당 릴리스 태그(`macos-v*` / `windows-v*`)에서 제공된다.
