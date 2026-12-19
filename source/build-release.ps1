param(
    [string]$TargetDir = "",
    [string]$OutDir = "",
    [string]$MakensisPath = "",
    [switch]$SkipTests,
    [switch]$KeepBuildCache
)

$ErrorActionPreference = "Stop"

$sourceRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$workspaceRoot = Split-Path -Parent $sourceRoot
if (-not $TargetDir) { $TargetDir = Join-Path $workspaceRoot 'build-cache' }
if (-not $OutDir) { $OutDir = Join-Path $workspaceRoot 'app' }
$scratchDir = Join-Path $workspaceRoot 'scratch'
New-Item -ItemType Directory -Force -Path $scratchDir | Out-Null
$env:TEMP = $scratchDir
$env:TMP = $scratchDir
$env:ISLAND_DATA_DIR = Join-Path $scratchDir 'test-data'
$tauriManifest = Join-Path $sourceRoot "src-tauri\Cargo.toml"
$nsiScript = Join-Path $sourceRoot "installer\island.nsi"
$setupOut = Join-Path $OutDir "Island-1.3.10-Setup.exe"
$portableOut = Join-Path $OutDir "Island.exe"

if (-not $MakensisPath) {
    $MakensisPath = (Get-Command makensis.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
}
if (-not $MakensisPath -or -not (Test-Path -LiteralPath $MakensisPath -PathType Leaf)) {
    throw "Cannot find makensis.exe. Add NSIS to PATH or pass -MakensisPath with the full path to makensis.exe."
}

Write-Host "==> Checking release history and version numbers..."
node --test (Join-Path $sourceRoot "tests/releases.test.mjs")
if ($LASTEXITCODE -ne 0) { throw "Update source/releases.json and match all release versions." }

if (-not $SkipTests) {
    Write-Host "==> Checking frontend JS syntax..."
    Get-ChildItem (Join-Path $sourceRoot "dist\assets\*.js") | ForEach-Object {
        node --check $_.FullName
        if ($LASTEXITCODE -ne 0) { throw "JS syntax check failed: $($_.Name)" }
    }

    Write-Host "==> Running desktop tools tests..."
    node --test (Join-Path $sourceRoot "tests/deskTools.test.mjs")
    if ($LASTEXITCODE -ne 0) { throw "Desktop tools tests failed." }

    Write-Host "==> Running Rust test suite..."
    $env:CARGO_TARGET_DIR = $TargetDir
    cargo +stable-x86_64-pc-windows-gnu test --locked --manifest-path $tauriManifest --lib --bin island -- --nocapture
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed." }
}

Write-Host "==> Building release binary..."
$env:CARGO_TARGET_DIR = $TargetDir
cargo +stable-x86_64-pc-windows-gnu build --locked --manifest-path $tauriManifest --release --bin island
if ($LASTEXITCODE -ne 0) { throw "cargo release build failed." }

$releaseExe = Join-Path $TargetDir "release\island.exe"
if (-not (Test-Path $releaseExe)) { throw "Built binary not found: $releaseExe" }

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
# A build must not stop another checkout's running Island process.
if (Get-Process -Name Island -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $portableOut }) {
    throw "Close $portableOut before replacing this working copy."
}

Copy-Item $releaseExe $portableOut -Force

Write-Host "==> Packaging public NSIS installer & uninstaller..."
& $MakensisPath "/DSOURCE_EXE=$releaseExe" "/DOUT_FILE=$setupOut" $nsiScript
if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code $LASTEXITCODE" }

if (-not $KeepBuildCache -and (Test-Path $TargetDir)) {
    $resolvedTarget = (Resolve-Path -LiteralPath $TargetDir).Path
    $expectedTarget = [IO.Path]::GetFullPath((Join-Path $workspaceRoot 'build-cache'))
    if ($resolvedTarget -ne $expectedTarget) { throw "Refusing to delete a custom target directory: $resolvedTarget" }
    Write-Host "==> Cleaning build cache ($TargetDir)..."
    Remove-Item -LiteralPath $resolvedTarget -Recurse -Force
}

Write-Host "==> Done:"
Write-Host "    Installer : $setupOut ($([math]::Round((Get-Item $setupOut).Length / 1MB, 2)) MB)"
Write-Host "    Executable: $portableOut ($([math]::Round((Get-Item $portableOut).Length / 1MB, 2)) MB)"
