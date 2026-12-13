param([Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$Stage=[IO.Path]::GetFullPath($Stage)
New-Item -ItemType Directory $Stage | Out-Null
$env:DirectoryBuildPropsPath="$PSScriptRoot\Directory.Build.props"
$env:WindowsTargetPlatformVersion='10.0.28000.0'
nuget restore "$PSScriptRoot/packages.config" -PackagesDirectory "$PSScriptRoot/packages" -NonInteractive
$wdk="$PSScriptRoot/packages/Microsoft.Windows.WDK.x64.10.0.28000.3231/c"
$env:PATH="$wdk/tools/10.0.28000.0/x64;$wdk/bin/10.0.28000.0/x86;$env:PATH"
cl /std:c++17 /MT /EHsc /W4 "$PSScriptRoot/broker/broker.cpp" /Fe:"$Stage/StrokeSpanBroker.exe" advapi32.lib
if ($LASTEXITCODE) {throw 'Broker build failed'}
$failures=@()
foreach ($device in 'Pen','Display','Mic') {
    $out="$Stage/Drivers/$device"
    try {
        switch ($device) {
            'Pen' {
                msbuild "$PSScriptRoot/pen/StrokeSpanPen.vcxproj" /p:Configuration=Release /p:Platform=x64 /p:SignMode=Off /m
                if ($LASTEXITCODE) {throw 'VHF build failed'}
                New-Item -ItemType Directory -Force $out | Out-Null
                Copy-Item "$PSScriptRoot/pen/StrokeSpanPen.inf" $out
                $sys=Get-ChildItem "$PSScriptRoot/pen" -Recurse -Filter StrokeSpanPen.sys | Select-Object -First 1
                Copy-Item $sys.FullName $out
            }
            'Display' { & "$PSScriptRoot/display/build.ps1" -OutputDir $out }
            'Mic' { & "$PSScriptRoot/microphone/build.ps1" -OutputDir $out }
        }
        infverif /w "$out/StrokeSpan$device.inf"
        if ($LASTEXITCODE) { throw 'Invalid INF' }
    } catch { $failures+=$device; Write-Warning $_.Exception.Message }
}
if ($failures) {throw "Failed: $failures"}
