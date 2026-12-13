param([Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') {throw 'Ephemeral GitHub runner required'}
$Stage=(Resolve-Path $Stage).Path
# Every step prints its start so a stuck signing call is visible in the CI log.
function Step([string]$what) { Write-Host ("ss05 {0:HH:mm:ss} {1}" -f (Get-Date), $what) }
Step "create certificate"
$cert=New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=StrokeSpan Disposable Driver Lab' -KeyExportPolicy NonExportable -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddDays(14)
try {
    Step "export certificate"
    Export-Certificate -Cert $cert -FilePath "$Stage/StrokeSpan-Test.cer" | Out-Null
    Step "trust certificate"
    # Writing Cert:\CurrentUser\Root never returns on hosted runners (three APIs tried);
    # certutil into the machine store takes under a second.
    certutil -addstore -f Root "$Stage/StrokeSpan-Test.cer" | Out-Null
    foreach ($device in 'Display','Mic','Pen') {
        $dir="$Stage/Drivers/$device"
        $ext=if ($device -eq 'Display') {'dll'} else {'sys'}
        Step "sign $device binary"
        signtool sign /fd SHA256 /sha1 $cert.Thumbprint "$dir/StrokeSpan$device.$ext"
        Step "catalogue $device"
        & "$PSScriptRoot/packages/Microsoft.Windows.WDK.x64.10.0.26100.6584/c/bin/10.0.26100.0/x86/Inf2Cat.exe" "/driver:$dir" /os:10_X64 /uselocaltime
        Step "sign $device catalogue"
        signtool sign /fd SHA256 /sha1 $cert.Thumbprint "$dir/StrokeSpan$device.cat"
    }
    Step "build MSI"
    & "$PSScriptRoot/../installer/build.ps1" -Stage $Stage
    Step "sign MSI"
    signtool sign /fd SHA256 /sha1 $cert.Thumbprint "$Stage/StrokeSpan-Test.msi"
    Step "verify MSI"
    signtool verify /pa "$Stage/StrokeSpan-Test.msi"
} finally {
    Remove-Item "Cert:\LocalMachine\Root\$($cert.Thumbprint)" -ErrorAction SilentlyContinue
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)" -DeleteKey
}
