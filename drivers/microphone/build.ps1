param([Parameter(Mandatory)][string]$OutputDir)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$revision = 'bc620750290b6bd463a8168ade5e54255ab9cac7'
$out = [IO.Path]::GetFullPath($OutputDir)
$src = Join-Path ([IO.Path]::GetTempPath()) ('ss-mic-' + [guid]::NewGuid())
try {
    git init -q $src
    git -C $src remote add origin https://github.com/microsoft/Windows-driver-samples.git
    git -C $src sparse-checkout set audio/sysvad
    git -C $src fetch -q --filter=blob:none --depth=1 origin $revision
    git -C $src checkout -q --detach FETCH_HEAD
    git -C $src submodule update --init --depth=1 -- wil
    python "$PSScriptRoot/prepare.py" $src
    $audio = "$src/audio/sysvad"
    foreach ($project in 'EndpointsCommon','TabletAudioSample') {
        msbuild "$audio/$project/$project.vcxproj" /t:Build /p:Configuration=Release /p:Platform=x64 /p:SignMode=Off /p:DriverTargetPlatform=Desktop /m
        if ($LASTEXITCODE) { throw "$project failed" }
    }
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    foreach ($name in 'StrokeSpanMic.inf','StrokeSpanMic.sys') {
        $files = @(Get-ChildItem "$audio/TabletAudioSample" -Recurse -File -Filter $name)
        if ($files.Count -ne 1) { throw "Expected one $name, got $($files.Count)" }
        Copy-Item $files[0].FullName $out
    }
} finally {
    if (Test-Path $src) { Remove-Item -Force -Recurse $src }
}
