param([Parameter(Mandatory = $true)][string]$OutputDir)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$revision = 'bc620750290b6bd463a8168ade5e54255ab9cac7'
$expected = '95d6b8d56060ff54385caaaab088c4593887c47b2b113d4fe4f4d4580a1326a8'
$out = [IO.Path]::GetFullPath($OutputDir)
$work = Join-Path ([IO.Path]::GetTempPath()) ('strokespan-idd-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $archive = Join-Path $work 'upstream.tar.gz'
    Invoke-WebRequest -Uri "https://codeload.github.com/microsoft/Windows-driver-samples/tar.gz/$revision" -OutFile $archive
    if ((Get-FileHash -Algorithm SHA256 $archive).Hash -ne $expected) { throw 'Upstream archive SHA-256 mismatch' }
    $prefix = "Windows-driver-samples-$revision/video/IndirectDisplay/IddSampleDriver"
    & tar -xzf $archive -C $work $prefix
    if ($LASTEXITCODE -ne 0) { throw 'Upstream extraction failed' }
    $source = Join-Path $work $prefix
    Push-Location $source
    try {
        & git -c core.autocrlf=false apply --check (Join-Path $PSScriptRoot 'strokespan-idd.patch')
        if ($LASTEXITCODE -ne 0) { throw 'Patch does not apply to upstream' }
        & git -c core.autocrlf=false apply (Join-Path $PSScriptRoot 'strokespan-idd.patch')
        if ($LASTEXITCODE -ne 0) { throw 'Patch application failed' }
        $inf = Join-Path $source 'StrokeSpanDisplay.inf'
        $text = [IO.File]::ReadAllText($inf).Replace('%12%\UMDF\','%13%\').Replace('UMDriverCopy=12,UMDF','UMDriverCopy=13').Replace('IddCx0102','IddCx0104')
        [IO.File]::WriteAllText($inf, $text, [Text.Encoding]::Unicode)
        $msbuild = (Get-Command msbuild.exe -ErrorAction Stop).Source
        & $msbuild 'IddSampleDriver.vcxproj' /t:Build /p:Configuration=Release /p:Platform=x64 /p:TargetName=StrokeSpanDisplay /p:SignMode=Off /m
        if ($LASTEXITCODE -ne 0) { throw 'MSBuild failed' }
        $packages = @(Get-ChildItem -Path $source -Recurse -Filter 'StrokeSpanDisplay.inf' | Where-Object { (Test-Path (Join-Path $_.DirectoryName 'StrokeSpanDisplay.cat')) -and (Test-Path (Join-Path $_.DirectoryName 'StrokeSpanDisplay.dll')) })
        if ($packages.Count -ne 1) { throw "Expected one driver package, found $($packages.Count)" }
        New-Item -ItemType Directory -Force -Path $out | Out-Null
        $package = $packages[0].DirectoryName
        foreach ($name in @('StrokeSpanDisplay.inf', 'StrokeSpanDisplay.dll', 'StrokeSpanDisplay.cat')) {
            $file = Join-Path $package $name
            if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing package file: $name" }
            if (Test-Path -LiteralPath (Join-Path $out $name)) { throw "Output already exists: $name" }
        }
        foreach ($name in @('StrokeSpanDisplay.inf', 'StrokeSpanDisplay.dll', 'StrokeSpanDisplay.cat')) {
            Copy-Item -LiteralPath (Join-Path $package $name) -Destination $out
            Write-Output (Join-Path $out $name)
        }
    } finally { Pop-Location }
} finally { Remove-Item -LiteralPath $work -Recurse -Force }
