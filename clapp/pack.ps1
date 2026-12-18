# Builds PCBCraft for Windows and packs it as a clapp: clapp/out/com.breksos.pcbcraft-windows-x64.clapp.
param(
    # The cargo profile to build and take the programs from.
    [string]$CargoProfile = 'release',
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if (-not $SkipBuild) {
    Push-Location $root
    try { cargo build --locked --profile $CargoProfile -p pcbcraft -p pcbcraft-agent } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw 'the build failed' }
}
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$built = Join-Path $target $CargoProfile

# The folder that becomes the package: only what is listed here goes in.
$pkg = Join-Path $PSScriptRoot 'pkg'
if (Test-Path $pkg) { Remove-Item $pkg -Recurse -Force }
foreach ($dir in 'bin', 'assets', 'licenses') { [void](New-Item -ItemType Directory -Force (Join-Path $pkg $dir)) }
Copy-Item (Join-Path $PSScriptRoot 'clatch.json') $pkg
Copy-Item (Join-Path $PSScriptRoot 'assets\*.png') (Join-Path $pkg 'assets')
Copy-Item (Join-Path $built 'pcbcraft.exe'), (Join-Path $built 'pcbcraft-agent.exe') (Join-Path $pkg 'bin')
Get-ChildItem $root -File | Where-Object { $_.Name -match '^(LICENSE|NOTICE|ATTRIBUTION\.md|THIRD)' } | Copy-Item -Destination (Join-Path $pkg 'licenses')

$manifest = Get-Content (Join-Path $pkg 'clatch.json') -Raw | ConvertFrom-Json
$out = Join-Path $PSScriptRoot 'out'
[void](New-Item -ItemType Directory -Force $out)

$clatch = Get-Command clatch -ErrorAction SilentlyContinue
$clatch = if ($clatch) { $clatch.Source } else { Join-Path $env:LOCALAPPDATA 'Clatch\bin\clatch.exe' }
if (Test-Path $clatch) {
    & $clatch validate $pkg
    if ($LASTEXITCODE -ne 0) { throw 'the package does not meet the contract' }
    Push-Location $out
    try { & $clatch pack $pkg } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw 'packing failed' }
} else {
    # No launcher here (a CI runner): check that the files the manifest names exist, then zip the
    # depot rooted at clatch.json with forward-slash entry names, which is what a .clapp is.
    Write-Host 'clatch not found: checking the depot and packing it directly'
    foreach ($file in @($manifest.icon, $manifest.banner, $manifest.launch.windows, "$($manifest.connector.cliBin).exe")) {
        if (-not $file -or -not (Test-Path (Join-Path $pkg $file) -PathType Leaf)) { throw "the package lacks $file" }
    }
    $archive = Join-Path $out "$($manifest.id)-windows-x64.clapp"
    if (Test-Path $archive) { Remove-Item $archive -Force }
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::Open($archive, 'Create')
    try {
        foreach ($file in Get-ChildItem $pkg -Recurse -File) {
            $entry = $file.FullName.Substring($pkg.Length + 1).Replace('\', '/')
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $file.FullName, $entry, [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally { $zip.Dispose() }
}
Get-ChildItem $out -File | Select-Object Name, Length
