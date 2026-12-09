#Requires -Version 7.0
param(
    [switch]$Static
)

$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RootDir

if ($env:NCVI_BUILD_VERSION -and -not [string]::IsNullOrWhiteSpace($env:NCVI_BUILD_VERSION)) {
    $Version = $env:NCVI_BUILD_VERSION.Trim()
} else {
    $CargoToml = Get-Content (Join-Path $RootDir "Cargo.toml") -Raw -Encoding UTF8
    if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine version from Cargo.toml"
    }
}

$PkgName = "ncvi-$Version-windows-x86_64"
$DistDir = Join-Path $RootDir "dist"
$StageDir = Join-Path $DistDir $PkgName
$ZipPath = Join-Path $DistDir "$PkgName.zip"
$SumsPath = Join-Path $DistDir "SHA256SUMS-windows.txt"

Write-Host "[package-windows] Generating Windows .ico and 32x32 RGBA window icon..."
$PyCmd = if (Get-Command python -ErrorAction SilentlyContinue) { "python" } else { "python3" }
& $PyCmd (Join-Path $RootDir "scripts\generate_icons.py") `
    --windows-ico (Join-Path $RootDir "packaging\windows\ncvi.ico") `
    --window-icon-rgba (Join-Path $RootDir "packaging\windows\ncvi-icon-32.rgba")
if ($LASTEXITCODE -ne 0) { throw "Icon generation failed" }

$VcpkgTriplet = if ($Static) { "x64-windows-static-md" } else { "x64-windows" }
$CandidatePrefixes = New-Object System.Collections.Generic.List[string]
if ($env:NETCDF_DIR) { $CandidatePrefixes.Add($env:NETCDF_DIR) }
if ($env:VCPKG_ROOT) { $CandidatePrefixes.Add((Join-Path $env:VCPKG_ROOT "installed\$VcpkgTriplet")) }
$CandidatePrefixes.Add("C:\vcpkg\installed\$VcpkgTriplet")

$VcpkgInstalled = $CandidatePrefixes | Where-Object {
    $_ -and (Test-Path (Join-Path $_ "lib\netcdf.lib"))
} | Select-Object -First 1

if (-not $VcpkgInstalled) {
    throw "vcpkg prefix with netcdf.lib not found (checked: $($CandidatePrefixes -join ', ')). Install netcdf-c:$VcpkgTriplet and hdf5:$VcpkgTriplet."
}

$VcpkgBin = Join-Path $VcpkgInstalled "bin"
if ((Test-Path $VcpkgBin) -and -not (($env:PATH -split ';') -contains $VcpkgBin)) {
    $env:PATH = "$VcpkgBin;$env:PATH"
}

$env:NETCDF_DIR = $VcpkgInstalled
$env:HDF5_DIR = $VcpkgInstalled
$env:HDF5_USE_FILE_LOCKING = "FALSE"

Write-Host "[package-windows] Building ncvi $Version (x86_64-pc-windows-msvc, triplet=$VcpkgTriplet)..."
cargo build --release --bin ncvi
if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

if (Test-Path $StageDir) { Remove-Item $StageDir -Recurse -Force }
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }

New-Item -ItemType Directory -Path $StageDir -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $StageDir "profiles") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $StageDir "docs\windows\ko") -Force | Out-Null
New-Item -ItemType Directory -Path (Join-Path $StageDir "docs\ko") -Force | Out-Null

$BuiltExe = Join-Path $RootDir "target\release\ncvi.exe"
$DestExe = Join-Path $StageDir "ncvi.exe"
Copy-Item $BuiltExe $DestExe -Force

if (-not $Static) {
    $Dumpbin = Get-Command dumpbin.exe -ErrorAction SilentlyContinue
    if (-not $Dumpbin) {
        throw "dumpbin.exe not found on PATH. Run inside an MSVC Developer Shell (e.g. ilammy/msvc-dev-cmd)."
    }

    $SystemDllPatterns = @(
        '^KERNEL32\.dll$', '^USER32\.dll$', '^GDI32\.dll$', '^OLE32\.dll$', '^OLEAUT32\.dll$',
        '^SHELL32\.dll$', '^COMCTL32\.dll$', '^COMDLG32\.dll$', '^ADVAPI32\.dll$', '^SHLWAPI\.dll$',
        '^SHCORE\.dll$', '^POWRPROF\.dll$', '^SETUPAPI\.dll$', '^CFGMGR32\.dll$', '^COMBASE\.dll$',
        '^D3DCOMPILER_47\.dll$', '^NCRYPT\.dll$', '^PSAPI\.dll$', '^WINTRUST\.dll$', '^NETAPI32\.dll$',
        '^AVRT\.dll$', '^CONCRT140\.dll$', '^MPR\.dll$', '^DBGHELP\.dll$', '^WININET\.dll$', '^WINSPOOL\.DRV$',
        '^DXGI\.dll$', '^D3D12\.dll$', '^D3D11\.dll$', '^OPENGL32\.dll$', '^WS2_32\.dll$',
        '^CRYPT32\.dll$', '^BCRYPT\.dll$', '^WINMM\.dll$', '^IMM32\.dll$', '^UXTHEME\.dll$',
        '^DWMAPI\.dll$', '^VERSION\.dll$', '^USERENV\.dll$', '^PROPSYS\.dll$', '^WINHTTP\.dll$',
        '^WLDAP32\.dll$', '^NORMALIZ\.dll$', '^SECUR32\.dll$', '^IPHLPAPI\.dll$',
        '^RPCRT4\.dll$', '^NTDLL\.dll$', '^MSVCRT\.dll$', '^UCRTBASE\.dll$', '^SECHOST\.dll$',
        '^API-MS-WIN-.*\.dll$', '^EXT-MS-WIN-.*\.dll$', '^VCRUNTIME.*\.dll$', '^MSVCP.*\.dll$'
    )

    function Test-IsSystemDll([string]$Name) {
        foreach ($pat in $SystemDllPatterns) {
            if ($Name -imatch $pat) { return $true }
        }
        return $false
    }

    function Get-Dependents([string]$BinaryPath) {
        $lines = & dumpbin.exe /nologo /dependents $BinaryPath 2>$null
        $deps = New-Object System.Collections.Generic.List[string]
        $inSection = $false
        foreach ($line in $lines) {
            if ($line -match 'Image has the following dependencies:') {
                $inSection = $true
                continue
            }
            if ($inSection) {
                $t = $line.Trim()
                if ($t -eq "") {
                    if ($deps.Count -gt 0) { break }
                    continue
                }
                if ($t -match 'Summary') { break }
                if ($t -match '^[^\s]+\.(dll|drv)$') {
                    $deps.Add($t)
                }
            }
        }
        return $deps
    }

    $Queue = New-Object System.Collections.Generic.Queue[string]
    $Visited = New-Object System.Collections.Generic.HashSet[string] ([System.StringComparer]::OrdinalIgnoreCase)
    $CopiedDlls = New-Object System.Collections.Generic.List[string]
    $Queue.Enqueue($DestExe)

    while ($Queue.Count -gt 0) {
        $Cur = $Queue.Dequeue()
        foreach ($DepName in (Get-Dependents $Cur)) {
            if (Test-IsSystemDll $DepName) { continue }
            if ($Visited.Contains($DepName)) { continue }

            $SrcDll = Join-Path $VcpkgBin $DepName
            if (-not (Test-Path $SrcDll)) {
                $SysDll = Join-Path $env:SystemRoot "System32\$DepName"
                if (Test-Path $SysDll) {
                    $null = $Visited.Add($DepName)
                    continue
                }
                throw "Required non-system DLL '$DepName' (requested by '$Cur') was not found in '$VcpkgBin' or System32."
            }
            $DstDll = Join-Path $StageDir $DepName
            Copy-Item $SrcDll $DstDll -Force
            $null = $Visited.Add($DepName)
            $CopiedDlls.Add($DepName)
            $Queue.Enqueue($DstDll)
        }
    }
    Write-Host "[package-windows] Bundled $($CopiedDlls.Count) vcpkg DLLs: $($CopiedDlls -join ', ')"
}

# Bundle MSVC redistributable CRT DLLs so clean Windows PCs work without installing vc_redist.
$CrtCandidates = @()
if ($env:VCToolsRedistDir) {
    $CrtCandidates += Get-ChildItem -Path (Join-Path $env:VCToolsRedistDir "x64") -Filter "*.dll" -Recurse -ErrorAction SilentlyContinue |
        Where-Object {
            $_.Name -imatch '^(vcruntime140|vcruntime140_1|msvcp140)\.dll$' -and
            $_.DirectoryName -inotmatch '(onecore|spectre|debugcrt)' -and
            $_.DirectoryName -imatch 'Microsoft\.VC\d+\.CRT$'
        }
}
$MissingCrt = New-Object System.Collections.Generic.List[string]
foreach ($Name in @("vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll")) {
    $Picked = $CrtCandidates | Where-Object { $_.Name -ieq $Name } | Select-Object -First 1
    if ($Picked) {
        Copy-Item $Picked.FullName (Join-Path $StageDir $Name) -Force
        Write-Host "[package-windows] Bundled CRT DLL: $Name"
    } else {
        $MissingCrt.Add($Name)
        Write-Warning "[package-windows] CRT DLL not found (VCToolsRedistDir='$env:VCToolsRedistDir'): $Name"
    }
}
if ($MissingCrt.Count -gt 0) {
    Write-Warning "[package-windows] Missing CRT DLL(s): $($MissingCrt -join ', '). Clean Windows PCs without vc_redist may fail to launch ncvi.exe."
}

# Explicit allowlist of end-user documentation (excludes internal design docs, BUILD.md, and macOS docs)
Copy-Item (Join-Path $RootDir "README.md") $StageDir -Force
Copy-Item (Join-Path $RootDir "LICENSE") $StageDir -Force
Copy-Item (Join-Path $RootDir "THIRD_PARTY_NOTICES") $StageDir -Force
Copy-Item (Join-Path $RootDir "CITATION.cff") $StageDir -Force

Copy-Item (Join-Path $RootDir "profiles\README.md") (Join-Path $StageDir "profiles") -Force
Copy-Item (Join-Path $RootDir "profiles\era5.toml") (Join-Path $StageDir "profiles") -Force
Copy-Item (Join-Path $RootDir "profiles\cmip6.toml") (Join-Path $StageDir "profiles") -Force

$WinDocsEn = @(
    "USER_GUIDE.md",
    "manual.html"
)
foreach ($Doc in $WinDocsEn) {
    Copy-Item (Join-Path $RootDir "docs\windows\$Doc") (Join-Path $StageDir "docs\windows") -Force
}

$WinDocsKo = @(
    "USER_GUIDE.md",
    "manual.html"
)
foreach ($Doc in $WinDocsKo) {
    Copy-Item (Join-Path $RootDir "docs\windows\ko\$Doc") (Join-Path $StageDir "docs\windows\ko") -Force
}

$SharedDocsKo = @(
    "README.md",
    "PROFILES.md"
)
foreach ($Doc in $SharedDocsKo) {
    Copy-Item (Join-Path $RootDir "docs\ko\$Doc") (Join-Path $StageDir "docs\ko") -Force
}

Write-Host "[package-windows] Creating $ZipPath..."
Compress-Archive -Path $StageDir -DestinationPath $ZipPath -Force

$Hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
"$Hash  $PkgName.zip" | Out-File -FilePath $SumsPath -Encoding ascii
Write-Host "[package-windows] Done: $ZipPath ($Hash)"
