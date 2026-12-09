# TOML 보조 디스크립터와 프로필 가이드 (Experimental)

> **실험적 기능 안내 (Experimental):** TOML 보조 디스크립터(`-d`), 샘플 프로필(`-p`, `extends`), 그리고 TOML 초안 생성(`--emit-toml`, `:export-toml`) 기능은 현재 `ncvi 0.3.x`에서 실험적 단계로 제공된다. 아직 다양한 현업 자료 전반에 걸쳐 충분한 검증이 이루어진 상태가 아니며, 문법과 병합·진단 동작 방식도 향후 버전에서 하위 호환성 없이 변경될 수 있다. 따라서 샘플 프로필이나 생성된 TOML 초안을 그대로 신뢰하기보다, 반드시 `--diagnose` 및 창 안의 `:i @axes`·`:i @diag`를 통해 좌표, 단위, 결측 마스킹이 의도대로 적용되었는지 사용자가 직접 확인하며 사용해야 한다.

현업에서 오가는 NetCDF와 Zarr 파일은 CF 규약을 온전히 따르지 않는 경우가 흔하다. 차원 이름이 낯설거나 결측값이 속성에 적혀 있지 않고, 투영 정보와 실제 좌표가 어긋나기도 한다. 이런 예외를 프로그램 내부의 암묵적 추측으로 덮으려 하면 조용히 틀린 그림을 그리게 되고, 파일을 열 때마다 `ncrename`이나 `ncatted`로 원본을 고치는 것은 번거롭고 위험하다.

`ncvi`는 원본 파일을 수정하지 않고 필요한 메타데이터만 바깥에서 덮어쓰는 부분 오버레이(partial overlay) 방식을 쓴다. 이때 데이터 폴더 안의 숨은 `.toml` 파일을 자동으로 읽지 않으며, 언제나 명령줄에서 명시한 디스크립터(`-d` 또는 위치 인자)와 프로필(`-p`)만 적용한다.

## 1. 기본 제공 샘플 프로필 (`era5`, `cmip6`)

배포판에는 널리 쓰이는 두 아카이브를 대상으로 TOML 오버레이 작성 방식을 보여주는 두 가지 **샘플 프로필**이 함께 제공된다(`ncvi --list-profiles`). 모든 후처리·부분 추출 변종을 완벽히 보장하는 고정 프리셋이 아니라, 곧바로 시험해 보거나 복사해 수정하기 위한 출발점이다.

- **`era5`** *(샘플)*: 표준 Copernicus CDS ERA5 및 ERA5-Land 자료(NetCDF·Zarr)용 예시 프로필. 신·구 차원 이름(`valid_time`/`time`, `pressure_level`/`level`) 매핑, 기압축 방향(`positive = "down"`), 보조 `expver` 변수 제외, 주요 지상·기압면 변수의 별칭(`temp2m`, `dew2m`, `precip`, `swdown`, `mslp` 등)을 정의한다.
- **`cmip6`** *(샘플)*: 표준 CMIP6 다중 모델 자료(NetCDF·Zarr)용 예시 프로필. 동일 격자 모델들은 앙상블 축으로 묶고 해상도가 다른 모델들은 다중 버퍼로 여는 `concat_axis = "auto"`, 파일별 고유 달력(`standard`, `noleap`, `360_day`) 보존, 결측치(`1e20`) 및 CF 변수 별칭(`tmean`, `tmin`, `tmax`, `precip`, `wind` 등)을 담고 있다.

보유한 ERA5·CMIP6 파일의 구성이 이 샘플과 다르거나 지역 수치모델·후처리 산출물을 다룰 때는, 샘플을 `~/.config/ncvi/profiles/`로 복사해 수정하거나(같은 이름이면 사용자 파일이 기본 샘플보다 우선한다) 아래의 진단 기능으로 실제 파일에서 TOML을 바로 생성해 사용한다.

## 2. 진단과 TOML 생성 워크플로

비표준 파일을 만났을 때는 `--diagnose`로 문제를 먼저 파악하고 `--emit-toml`로 디스크립터 초안을 만든다.

```bash
ncvi --diagnose dataset.nc
ncvi --emit-toml dataset.nc > fix.toml
```

`--diagnose`는 헤더 속성뿐 아니라 대표 슬라이스의 실제 값 분포를 함께 살핀다. 표준 논리축에 대응시킬 수 없는 차원이나 누락된 좌표는 `[UNKNOWN]`으로, 선언된 단위(`K` vs `°C`)나 범위와 실제 값이 어긋나는 지점·미선언 결측 의심값(`-9999`, `1e20`)은 `[MISMATCH]`로 구분해 출력한다.

`--emit-toml`이 생성한 `fix.toml`에는 파일 안에 들어 있는 모든 차원과 좌표·투영 후보 변수가 주석으로 정리되어 있고, 확정할 수 없는 자리는 `"unknown"`으로 표시되어 있다. `"unknown"`이 남아 있는 채로 `ncvi fix.toml`을 실행해도 안전 폴백(인덱스 격자·시간 등)으로 창이 열리며, 남은 미해결 항목은 상태줄과 `:i @diag`에서 확인할 수 있다.

주석에 적힌 후보를 참고해 필요한 줄만 고친 뒤에는 `ncvi fix.toml`로 직접 열거나, 같은 규약의 다른 파일에 `ncvi -d fix.toml other.nc`로 적용한다. 반복해서 다루는 포맷이라면 `[dataset]`의 `files` 항목만 빼고 `~/.config/ncvi/profiles/<이름>.toml`에 저장해 두면 어디서든 `ncvi -p <이름> data.nc`로 재사용할 수 있다.

## 3. 스키마 및 매핑 예시

```toml
version = 1
description = "Regional post-processed dataset overlay"
# extends = "era5"            # 단일 상속 또는 다중 상속 extends = ["cmip6", "site_base.toml"]

[dataset]
# files = ["case_*.nc"]       # 단일 실행형 TOML로 쓸 때 지정 (재사용 프로필에서는 생략)
concat_axis = "auto"          # "auto" | "time" | "ensemble" | "buffers"
duplicate_time = "last"       # "last" | "first" | "keep" | "error"

[axes.t]
dim = "rec"                   # 단일 차원명 또는 복수 차원 배열 dim = ["rec", "nt"]
coord = "obs_date"            # 숫자 CF 시간, 2D char(rec, strlen), 1D string 시각 변수 모두 지원
# units = "hours since 2025-01-01 00:00:00"
# calendar = "360_day"        # standard | proleptic_gregorian | noleap | 360_day | all_leap | julian
# time_format = "yyyymmddhh"  # 수치 코딩 시각 (yyyymmdd, yyyymmddhh, yyyymmddhhmm, CDO %Y%m%d.%f)

[axes.z]
dim = ["k_rho", "k_w"]        # 스태거드 격자 등 하나의 논리축에 여러 차원 이름 매핑 가능
coord = "plev"
units = "hPa"
positive = "down"             # "down" (기압·수심) | "up" (고도)

[axes.y]
dim = ["eta_rho", "eta_v"]

[axes.x]
dim = ["xi_rho", "xi_u"]

# 비정형 메시(ncol, nCells)나 관측소 지점 자료일 때:
# [axes.p]
# dim = "station"

[grid]
grid_type = "curvilinear"     # "regular_lat_lon" | "curvilinear" | "projected" | "unstructured"
lon_var = "glon_2d"           # 1D / 2D / 3D 경도 변수 ([x, y] 순서 배열은 자동으로 [y, x]로 정규화)
lat_var = "glat_2d"           # 1D / 2D / 3D 위도 변수
crs_var = "custom_lcc"        # 비표준 CF grid_mapping / CRS 변수명 지정
# proj = "+proj=lcc +lat_1=30 +lat_2=60 +lat_0=38 +lon_0=126 +datum=WGS84"  # 또는 "EPSG:5179"
# griddes_file = "domain.griddes"  # 외부 CDO griddes 파일 참조
# id_var = "stn_id"           # 비정형·관측소 지점의 식별자 변수 (char/string/int)

[variables.TMP_2M]
alias = "t2m"                 # / 검색 및 :d 수식에서 사용할 별칭
units = "K"
fill_value = -9999.0          # 결측값 보정 (missing_value, valid_min, valid_max 지원)
# scale_factor = 1.0
# add_offset = -273.15
# stagger_axis = "x"          # Arakawa-C 스태거 논리축 ("x" | "y" | "z")

[variables.aux_mask]
is_coordinate = true          # 보조 변수를 플롯 변수 목록에서 제외 (false 지정 시 강제 포함)

[defaults]
variable = "t2m"
colormap = "viridis"
```

TOML에 적은 차원명이나 좌표 변수명이 실제 파일에 없거나 길이가 맞지 않으면 조용히 무시하지 않고 `--diagnose`와 `:i @diag`에 `[MISMATCH]`와 파일 안의 후보 목록을 함께 알린다. 각 테이블과 필드의 전체 타입 명세는 레퍼런스 매뉴얼([macOS `../macos/ko/manual.html`](../macos/ko/manual.html#toml-schema) / [Windows `../windows/ko/manual.html`](../windows/ko/manual.html#toml-schema))에 정리되어 있다.

## 4. 적용 우선순위와 탐색 경로

여러 곳에서 같은 속성을 지정했을 때는 구체적인 쪽이 우선한다.

1. 실행 시 넘긴 CLI 옵션 (`-v`, `--expr`, `--cmap`, `--proj`, `--griddes`, `--concat-axis`, `-c`)
2. 명시적 개별 디스크립터 (`ncvi fix.toml` 또는 `ncvi -d fix.toml data.nc`)
3. 지정·상속 프로필 (`-p <이름>` 또는 디스크립터 내부의 `extends`)
4. 원본 파일 메타데이터
5. 최소 기본 추론

`-p <이름>`이나 `extends`에서 프로필 이름을 찾을 때는 다음 순서로 디렉토리를 살피며, 먼저 발견된 사용자 파일이 기본 제공 샘플 프로필보다 우선 적용된다(`ncvi --list-profiles`로 현재 경로 확인).

1. 디스크립터 파일이 놓인 디렉토리 (`extends` 상대 경로)
2. `$NCVI_PROFILE_DIR` 환경변수 경로 (macOS/Linux `:` 구분, Windows `;` 구분)
3. `~/.config/ncvi/profiles/` (Windows에서는 `%APPDATA%\ncvi\profiles\` 및 `%USERPROFILE%\.config\ncvi\profiles\`)
4. `ncvi.app/Contents/Resources/profiles/` 및 실행 파일 인접 `profiles/` (Windows에서는 `ncvi.exe`와 같은 폴더의 `profiles\`)
5. 현재 작업 디렉토리의 `./profiles/`
6. 실행 파일에 내장된 샘플 프로필 (`builtin:era5`, `builtin:cmip6`)
