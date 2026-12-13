param([Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$Stage=(Resolve-Path $Stage).Path
foreach ($device in 'Display','Mic','Pen') {
    $base="$Stage/Drivers/$device/StrokeSpan$device"
    $ext=if ($device -eq 'Display') {'dll'} else {'sys'}
    foreach ($file in "$base.$ext","$base.inf") {
        signtool verify /pa /c "$base.cat" $file
        if ($LASTEXITCODE) {throw "Driver catalog verification failed: $file"}
    }
}
wix build -arch x64 -d "Stage=$Stage" "$PSScriptRoot/StrokeSpan.wxs" -o "$Stage/StrokeSpan-Test.msi"
if ($LASTEXITCODE) { throw 'WiX build failed' }
