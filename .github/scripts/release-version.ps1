param([Parameter(Mandatory)][string]$Tag)

$ErrorActionPreference = 'Stop'
$metadata = cargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Cannot read Cargo metadata.' }
$version = ($metadata.packages | Where-Object name -eq 'netdisk').version
if (!$version -or $Tag -cne "v$version") {
    throw "Tag '$Tag' does not match Cargo version 'v$version'."
}
$version
