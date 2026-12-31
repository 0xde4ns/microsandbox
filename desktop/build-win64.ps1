# Build the network branch's native runtime and the Windows GPUI executable.
$ErrorActionPreference = "Stop"
$Target = "x86_64-pc-windows-msvc"
$Root = Split-Path -Parent $PSScriptRoot
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw "This build script requires a Windows x64 development machine."
}
Push-Location $Root
try {
    rustup target add $Target
    if ($LASTEXITCODE -ne 0) { throw "Failed to install Rust target" }
    cargo build --release --target $Target -p microsandbox-cli
    if ($LASTEXITCODE -ne 0) { throw "Microsandbox runtime build failed" }
    cargo test --manifest-path desktop/Cargo.toml --target $Target --lib
    if ($LASTEXITCODE -ne 0) { throw "Desktop adapter tests failed" }
    cargo build --release --manifest-path desktop/Cargo.toml --target $Target
    if ($LASTEXITCODE -ne 0) { throw "GPUI desktop build failed" }
    $Out = Join-Path $PSScriptRoot "release"
    New-Item -ItemType Directory -Force $Out | Out-Null
    Copy-Item "target/$Target/release/msb.exe" $Out -Force
    Copy-Item "desktop/target/$Target/release/microsandbox-desktop.exe" $Out -Force
    Compress-Archive -Path "$Out/msb.exe","$Out/microsandbox-desktop.exe" -DestinationPath "$Out/microsandbox-desktop-win64.zip" -Force
    Write-Host "Build output: $Out"
} finally { Pop-Location }
