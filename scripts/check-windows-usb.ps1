# Run from Windows PowerShell or PowerShell 7. Does not stop the installed host.
[CmdletBinding()]
param([switch]$ProbeOnly, [switch]$SetupRust, [switch]$Format)

$ErrorActionPreference = 'Stop'
$roots = @(
    $PSScriptRoot
    (Join-Path $PSScriptRoot 'strokespan')
    (Split-Path -Parent $PSScriptRoot)
)
$repo = $roots | Where-Object {
    (Test-Path -LiteralPath (Join-Path $_ 'Cargo.toml')) -and
    (Test-Path -LiteralPath (Join-Path $_ 'src\usb_runtime.rs'))
} | Select-Object -First 1
if (-not $repo -and -not $ProbeOnly) { throw 'Cannot locate StrokeSpan Cargo.toml. Run from the repository scripts directory.' }
if (-not $repo) { $repo = $PSScriptRoot }
Push-Location -LiteralPath $repo
try {
    $apple = Get-Service -Name 'Apple Mobile Device Service' -ErrorAction SilentlyContinue
    if ($apple) {
        Write-Host "Apple Mobile Device Service: $($apple.Status)"
    } else {
        Write-Host 'Apple Mobile Device Service not listed. Checking usbmux directly.'
    }

    $client = [Net.Sockets.TcpClient]::new()
    try {
        if (-not $client.ConnectAsync('127.0.0.1', 27015).Wait(3000)) {
            throw 'Connection timed out'
        }
        $stream = $client.GetStream()
        $stream.ReadTimeout = 3000
        $stream.WriteTimeout = 3000
        $xml = '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>MessageType</key><string>ListDevices</string><key>ProgName</key><string>StrokeSpan</string><key>ClientVersionString</key><string>StrokeSpan</string></dict></plist>'
        $payload = [Text.Encoding]::UTF8.GetBytes($xml)
        $writer = [IO.BinaryWriter]::new($stream)
        $writer.Write([int]($payload.Length + 16))
        $writer.Write([int]1)
        $writer.Write([int]8)
        $writer.Write([int]1)
        $writer.Write($payload)
        $writer.Flush()
        $reader = [IO.BinaryReader]::new($stream)
        $size = $reader.ReadUInt32()
        if ($size -lt 16 -or $size -gt 1048576 -or $reader.ReadUInt32() -ne 1 -or
            $reader.ReadUInt32() -ne 8 -or $reader.ReadUInt32() -ne 1) {
            throw 'Invalid usbmux header'
        }
        $reply = $reader.ReadBytes($size - 16)
        if ($reply.Length -ne ($size - 16)) { throw 'Incomplete usbmux response' }
        $doc = [Xml.XmlDocument]::new()
        $doc.XmlResolver = $null
        $doc.LoadXml([Text.Encoding]::UTF8.GetString($reply))
        $list = $doc.SelectSingleNode("/plist/dict/key[.='DeviceList']/following-sibling::*[1][self::array]")
        if ($null -eq $list) { throw 'No XML DeviceList in usbmux response' }
        $devices = $list.SelectNodes("dict[key[.='Properties']/following-sibling::*[1]/key[.='ConnectionType']/following-sibling::*[1][.='USB']]")
        Write-Host "usbmux USB device count: $($devices.Count)"
        if ($devices.Count -eq 0) { Write-Warning 'Unlock iPad and check the trust prompt and USB cable.' }
    } catch {
        Write-Warning "usbmux probe failed: $($_.Exception.Message)"
        if ($ProbeOnly) { throw }
    } finally {
        $client.Dispose()
    }
    if ($ProbeOnly) { return }

    Write-Host "Project: $repo"
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $cargoBin = Join-Path $cargoHome 'bin'
    if (($env:Path -split ';') -notcontains $cargoBin) {
        $env:Path = "$env:Path;$cargoBin"
    }
    if ($SetupRust) {
        if (-not (Get-Command rustup.exe -ErrorAction SilentlyContinue)) {
            if (Get-Command cargo.exe -ErrorAction SilentlyContinue) {
                throw 'Found standalone Cargo. Check your existing Rust installation before adding rustup.'
            }
            if (-not (Get-Command winget.exe -ErrorAction SilentlyContinue)) {
                throw 'Install rustup from https://rust-lang.org/install then run this script again.'
            }
            & winget.exe install --id Rustlang.Rustup --exact --source winget --interactive
            if (-not (Get-Command rustup.exe -ErrorAction SilentlyContinue)) {
                throw 'Rustup setup did not finish. Check the installer or reopen PowerShell and retry.'
            }
        }
        & rustup.exe toolchain install stable --profile minimal --component rustfmt --component clippy
        if ($LASTEXITCODE -ne 0) { throw 'Rust stable setup failed' }
    }
    if (-not (Get-Command cargo.exe -ErrorAction SilentlyContinue)) {
        throw 'Cargo not found. Run .\check-windows-usb.ps1 -SetupRust to install Rust.'
    }
    & cargo.exe --version
    if ($LASTEXITCODE -ne 0) { throw 'Cargo is not ready. Retry with -SetupRust.' }
    if ($Format) {
        & cargo.exe fmt --all
        if ($LASTEXITCODE -ne 0) { throw 'Formatting failed' }
    }
    & cargo.exe fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { throw 'Formatting check failed. Use -Format to apply rustfmt before checking.' }
    & cargo.exe clippy --locked --workspace --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Clippy failed' }
    & cargo.exe test --locked --workspace -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed' }
    & cargo.exe build --locked --release --bin pencil-display
    if ($LASTEXITCODE -ne 0) { throw 'Windows host build failed' }
    Write-Host 'Exit the old StrokeSpan tray app before opening the new pencil-display.exe.'
} finally {
    Pop-Location
}
