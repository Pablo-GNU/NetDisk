param([Parameter(Mandatory)][string]$Version)

$ErrorActionPreference = 'Stop'

function Get-VerifiedFile($Url, $Path, $Sha256) {
    Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Path
    if ((Get-FileHash $Path -Algorithm SHA256).Hash -ne $Sha256) {
        throw "SHA-256 mismatch for $Url"
    }
}

$release = Join-Path $env:CARGO_TARGET_DIR 'release'
# build.rs embeds this file in netdisk.exe. Cargo's OUT_DIR layout varies by
# version; require a unique match rather than guessing between stale builds.
$icons = @(Get-ChildItem -LiteralPath $release -Recurse -File -Filter 'netdisk.ico')
if ($icons.Count -eq 0) { throw 'No generated NetDisk icon found.' }
if ($icons.Count -gt 1) { throw "Multiple NetDisk icons under $release. Rebuild in a fresh CARGO_TARGET_DIR." }

$msi = Join-Path $env:RUNNER_TEMP 'winfsp.msi'
Get-VerifiedFile 'https://github.com/winfsp/winfsp/releases/download/v2.1/winfsp-2.1.25156.msi' `
    $msi '073a70e00f77423e34bed98b86e600def93393ba5822204fac57a29324db9f7a'

$setup = Join-Path $env:RUNNER_TEMP 'innosetup.exe'
Get-VerifiedFile 'https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe' `
    $setup 'a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c'
$dir = Join-Path $env:RUNNER_TEMP 'Inno Setup 6'
$process = Start-Process $setup -Wait -PassThru -ArgumentList @(
    '/PORTABLE=1', '/CURRENTUSER', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$dir`""
)
if ($process.ExitCode -ne 0) { throw "Inno Setup failed: $($process.ExitCode)" }
$iscc = Join-Path $dir 'ISCC.exe'

& $iscc "/DNetDiskVersion=$Version" "/DNetDiskExe=$release\netdisk.exe" `
    "/DNetDiskIcon=$($icons[0].FullName)" "/DWinFspMsi=$msi" "/DOutputPath=$env:RUNNER_TEMP" installer\netdisk.iss
if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed: $LASTEXITCODE" }

$name = "NetDisk-Setup-$Version.exe"
$path = Join-Path $env:RUNNER_TEMP $name
$hash = (Get-FileHash $path -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $name" | Set-Content -Encoding ascii "$path.sha256"
