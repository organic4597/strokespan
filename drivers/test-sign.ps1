param([Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') {throw 'Ephemeral GitHub runner required'}
$Stage=(Resolve-Path $Stage).Path
$cert=New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=StrokeSpan Disposable Driver Lab' -KeyExportPolicy NonExportable -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddDays(14)
try {
    Export-Certificate -Cert $cert -FilePath "$Stage/StrokeSpan-Test.cer" | Out-Null
    Import-Certificate -FilePath "$Stage/StrokeSpan-Test.cer" -CertStoreLocation Cert:\CurrentUser\Root | Out-Null
    foreach ($device in 'Display','Mic','Pen') {
        $dir="$Stage/Drivers/$device"
        $ext=if ($device -eq 'Display') {'dll'} else {'sys'}
        signtool sign /fd SHA256 /sha1 $cert.Thumbprint "$dir/StrokeSpan$device.$ext"
        & "$PSScriptRoot/packages/Microsoft.Windows.WDK.x64.10.0.26100.6584/c/bin/10.0.26100.0/x86/Inf2Cat.exe" "/driver:$dir" /os:10_X64 /uselocaltime
        signtool sign /fd SHA256 /sha1 $cert.Thumbprint "$dir/StrokeSpan$device.cat"
    }
    & "$PSScriptRoot/../installer/build.ps1" -Stage $Stage
    signtool sign /fd SHA256 /sha1 $cert.Thumbprint "$Stage/StrokeSpan-Test.msi"
    signtool verify /pa "$Stage/StrokeSpan-Test.msi"
} finally {
    Remove-Item "Cert:\CurrentUser\Root\$($cert.Thumbprint)" -ErrorAction SilentlyContinue
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)" -DeleteKey
}
