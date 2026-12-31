#Requires -Version 5.1
param([string]$KernelBundle, [string]$Agentd)
$ErrorActionPreference = "Stop"
$Target = "x86_64-pc-windows-msvc"
$Root = Split-Path -Parent $PSScriptRoot
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw "Windows x64 development machine required."
}
Push-Location $Root
try {
    rustup target add $Target
    if ($LASTEXITCODE -ne 0) { throw "Failed to install Rust target" }
    if (-not $KernelBundle) {
        git submodule update --init --recursive vendor/libkrunfw
        if ($LASTEXITCODE -ne 0) { throw "Firmware submodule initialization failed" }
        & "$Root/scripts/dev-windows.ps1" build-krunfw-kernel
        if ($LASTEXITCODE -ne 0) { throw "Firmware kernel generation failed" }
        $KernelBundle = "$Root/vendor/libkrunfw/kernel.c"
    }
    if (-not $Agentd) {
        & "$Root/scripts/dev-windows.ps1" build-agentd
        if ($LASTEXITCODE -ne 0) { throw "Agentd build failed" }
        $Agentd = "$Root/build/agentd"
    }
    $env:MSD_KERNEL_BUNDLE = (Resolve-Path $KernelBundle).Path
    $env:MSB_EMBED_AGENTD_PATH = (Resolve-Path $Agentd).Path
    cargo test --manifest-path desktop/Cargo.toml --target $Target
    if ($LASTEXITCODE -ne 0) { throw "Desktop tests failed" }
    cargo build --release --manifest-path desktop/Cargo.toml --target $Target --bin msd
    if ($LASTEXITCODE -ne 0) { throw "GPUI desktop build failed" }
    $Exe = Join-Path $PSScriptRoot "target/$Target/release/msd.exe"
    # Verify PE subsystem and imports before packaging. This needs the normal MSVC environment.
    $Dumpbin = Get-Command dumpbin.exe -ErrorAction SilentlyContinue
    if ($Dumpbin) {
        $headers = & $Dumpbin.Source /headers $Exe | Out-String
        if ($LASTEXITCODE -ne 0 -or $headers -notmatch 'Windows GUI') { throw "msd.exe is not a GUI executable" }
        $imports = & $Dumpbin.Source /dependents $Exe | Out-String
        if ($LASTEXITCODE -ne 0 -or $imports -match '(?i)libkrunfw\.dll') { throw "Unexpected firmware DLL dependency" }
    } else { Write-Warning "dumpbin not in PATH; inspect the PE imports before release." }
    $Out = Join-Path $PSScriptRoot "release"
    New-Item -ItemType Directory -Force $Out | Out-Null
    Copy-Item $Exe "$Out/msd.exe" -Force
    Write-Host "Build output: $Out/msd.exe"
} finally { Pop-Location }
