param(
    [string]$DistDir = ""
)

$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
if ([string]::IsNullOrWhiteSpace($DistDir)) {
    $DistDir = Join-Path $RootDir "dist"
}

$CargoToml = Get-Content (Join-Path $RootDir "Cargo.toml") -Raw
if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
} else {
    throw "Could not determine version from Cargo.toml"
}

Write-Host "==> Building TX Converter v$Version for Windows (x86_64-pc-windows-msvc)..."
& cargo build --release --manifest-path (Join-Path $RootDir "Cargo.toml")
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$BinPath = Join-Path $RootDir "target\release\tx-converter.exe"
if (-not (Test-Path $BinPath)) {
    throw "Release binary not found at $BinPath"
}

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

$StandaloneExe = Join-Path $DistDir "tx-converter-v$Version-windows-x86_64.exe"
Copy-Item -Force $BinPath $StandaloneExe

$StageName = "tx-converter-v$Version-windows-x86_64"
$StageRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("txconv_" + [System.Guid]::NewGuid().ToString("N"))
$StageDir = Join-Path $StageRoot $StageName
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

try {
    Copy-Item -Force $BinPath (Join-Path $StageDir "tx-converter.exe")
    Copy-Item -Force (Join-Path $RootDir "txconverter_settings.json") (Join-Path $StageDir "txconverter_settings.json")
    Copy-Item -Force (Join-Path $RootDir "icon.ico") (Join-Path $StageDir "icon.ico")
    Copy-Item -Force (Join-Path $RootDir "README.md") (Join-Path $StageDir "README.md")

    $ZipPath = Join-Path $DistDir "$StageName.zip"
    if (Test-Path $ZipPath) {
        Remove-Item -Force $ZipPath
    }
    Compress-Archive -Path $StageDir -DestinationPath $ZipPath -CompressionLevel Optimal
    Write-Host "Built Windows standalone exe: $StandaloneExe"
    Write-Host "Built Windows portable zip:   $ZipPath"
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $StageRoot
}
