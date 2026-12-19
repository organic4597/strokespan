<#
.SYNOPSIS
    Builds PencilDisplay.ipa on Windows with Windows IPA Builder.

.DESCRIPTION
    Requires the toolchain described in README.md: LLVM, Swift for Windows,
    WindowsIPABuilder with sdks\iPhoneOS16.5.sdk, and Python 3.

    -FixLinker swaps the Swift toolchain's bundled ld64.lld (LLD 21, which
    refuses to link for platform iOS) for LLVM's ld64.lld. Run it once.

    -MinOs lowers the declared minimum below 16.0 by rewriting the Mach-O
    load command and Info.plist and re-signing. Required for TrollStore
    devices on iOS 15.x; those cannot be compiled for directly on Windows.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File build-ipa.ps1 -FixLinker
    powershell -ExecutionPolicy Bypass -File build-ipa.ps1 -MinOs 15.0
#>
param(
    [string]$Builder = 'D:\WorkPlace\Rea\tools\WindowsIPABuilder',
    [string]$Output = (Join-Path $PSScriptRoot 'build'),
    [string]$MinOs = '',
    [switch]$FixLinker
)

$ErrorActionPreference = 'Stop'

$swiftc = (Get-Command swiftc.exe -ErrorAction SilentlyContinue).Source
if (-not $swiftc) { throw 'swiftc not found on PATH. Install Swift for Windows.' }
$swiftBin = Split-Path -Parent $swiftc
$cli = Join-Path $Builder 'tools\ipabuilder-cli.exe'
$sdk = Join-Path $Builder 'sdks\iPhoneOS16.5.sdk'
foreach ($path in @($cli, $sdk)) {
    if (-not (Test-Path $path)) { throw "missing: $path" }
}

# git archive on Windows applies core.autocrlf, so the SDK lands with CRLF and
# swiftc fails with "error extracting version from module interface".
$interface = Join-Path $sdk 'usr\lib\swift\Swift.swiftmodule\arm64-apple-ios.swiftinterface'
if ((Get-Content -Raw -Path $interface) -match "`r`n") {
    Write-Host 'SDK has CRLF line endings; normalizing (one-time)...'
    & py.exe -3 (Join-Path $PSScriptRoot 'normalize-sdk.py') $sdk
    if ($LASTEXITCODE -ne 0) { throw 'SDK normalization failed' }
}

$lld = Join-Path $swiftBin 'ld64.lld.exe'
$lldVersion = (& $lld --version 2>&1 | Select-Object -First 1)
if ($FixLinker) {
    $backup = "$lld.swift-bundled"
    if (-not (Test-Path $backup)) { Copy-Item $lld $backup }
    Copy-Item 'C:\Program Files\LLVM\bin\ld64.lld.exe' $lld -Force
    $lldVersion = (& $lld --version 2>&1 | Select-Object -First 1)
    Write-Host "linker: $lldVersion (was the Swift-bundled build)"
} elseif ($lldVersion -match 'LLD 21\.') {
    throw "ld64.lld 21 cannot link for iOS. Re-run with -FixLinker."
}

New-Item -ItemType Directory -Force -Path $Output | Out-Null
& $cli build `
    --source (Join-Path $PSScriptRoot 'PencilDisplay') `
    --name PencilDisplay `
    --bundle-id dev.pencildisplay.ios `
    --developer 'Pencil Display' `
    --version 0.6.0 --build-number 39 `
    --min-ios 16.0 `
    --device ipad `
    --framework SwiftUI --framework UIKit --framework Foundation --framework Combine `
    --framework Security --framework CryptoKit --framework AVFoundation --framework Network --framework VideoToolbox --framework CoreImage --framework CoreMedia --framework CoreVideo --framework QuartzCore --framework PencilKit `
    --output $Output
if ($LASTEXITCODE -ne 0) { throw "ipabuilder-cli failed (exit $LASTEXITCODE)" }

$ipa = Join-Path $Output 'PencilDisplay.ipa'
& py.exe -3 (Join-Path $PSScriptRoot 'patch_ipa.py') $ipa
if ($LASTEXITCODE -ne 0) { throw "patch_ipa.py failed (exit $LASTEXITCODE)" }

if ($MinOs) {
    $retargeted = Join-Path $Output "PencilDisplay-$MinOs.ipa"
    Copy-Item $ipa $retargeted -Force
    & py.exe -3 (Join-Path $PSScriptRoot 'retarget_ipa.py') $retargeted `
        --min-os $MinOs --ldid (Join-Path $Builder 'tools\ldid.exe')
    if ($LASTEXITCODE -ne 0) { throw "retarget_ipa.py failed (exit $LASTEXITCODE)" }
    $ipa = $retargeted
}

$hash = (Get-FileHash $ipa -Algorithm SHA256).Hash.ToLower()
$size = (Get-Item $ipa).Length
Write-Host ""
Write-Host "IPA: $ipa"
Write-Host "Size: $size bytes"
Write-Host "SHA-256: $hash"
