$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
$cargoPath = if ($cargo) { $cargo.Source } else { Join-Path $HOME '.cargo\bin\cargo.exe' }
if (-not (Test-Path -LiteralPath $cargoPath)) { throw 'Rust 1.99.1 is required; install the pinned toolchain and make cargo available.' }

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$crt = $env:VC_REDIST_DIR
if (-not $crt) {
  if (-not (Test-Path -LiteralPath $vswhere)) { throw 'Visual Studio 2022 C++ Build Tools are required to locate the Visual C++ runtime.' }
  $vs = (& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1).Trim()
  if (-not $vs) { throw 'No Visual Studio installation with the C++ build tools was found; set VC_REDIST_DIR to its x64 Microsoft.VC*.CRT folder.' }
  $versionFile = Join-Path $vs 'VC\Auxiliary\Build\Microsoft.VCRedistVersion.default.txt'
  if (-not (Test-Path -LiteralPath $versionFile)) { throw "Visual C++ runtime version file not found: $versionFile" }
  $redistVersion = (Get-Content -Raw -LiteralPath $versionFile).Trim()
  $crt = Get-ChildItem -Directory -Path (Join-Path $vs "VC\Redist\MSVC\$redistVersion\x64\Microsoft.VC*.CRT") |
    Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (-not $crt -or -not (Test-Path -LiteralPath $crt)) { throw "Visual C++ runtime folder not found: $crt" }
foreach ($file in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
  if (-not (Test-Path -LiteralPath (Join-Path $crt $file))) { throw "Visual C++ runtime is missing ${file}: $crt" }
}

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$null = & $cargoPath build --release --locked -p getnotic-app -p getnotic-cli
if ($LASTEXITCODE -ne 0) { throw "Cargo build failed with exit code $LASTEXITCODE" }
foreach ($binary in 'getnotic.exe', 'getnotic-cli.exe') {
  if (-not (Test-Path -LiteralPath (Join-Path $target "release\$binary"))) {
    throw "Cargo build succeeded but release binary is missing: $binary"
  }
}

$dist = Join-Path $root 'dist'
$stage = Join-Path $dist "GetNotic-$version-windows-x86_64"
if (Test-Path -LiteralPath $stage) {
  $resolvedDist = (Resolve-Path -LiteralPath $dist).Path.TrimEnd('\') + '\'
  $resolvedStage = (Resolve-Path -LiteralPath $stage).Path
  if (-not $resolvedStage.StartsWith($resolvedDist, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Refusing to replace a staging directory outside dist: $resolvedStage"
  }
  Remove-Item -LiteralPath $resolvedStage -Recurse -Force
}
New-Item -ItemType Directory -Path (Join-Path $stage 'vc-runtime') -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $target 'release\getnotic.exe'), (Join-Path $target 'release\getnotic-cli.exe') -Destination $stage
Copy-Item -LiteralPath (Join-Path $root 'packaging\icons\getnotic.ico') -Destination $stage
Copy-Item -LiteralPath (Join-Path (Split-Path -Parent $root) 'LICENSE') -Destination (Join-Path $stage 'LICENSE.txt')
Copy-Item -LiteralPath (Join-Path (Split-Path -Parent $root) 'THIRD_PARTY_NOTICES.md') -Destination $stage
Copy-Item -LiteralPath (Join-Path (Split-Path -Parent $root) 'LICENSES') -Destination $stage -Recurse
Copy-Item -LiteralPath (Join-Path $crt 'msvcp140.dll'), (Join-Path $crt 'vcruntime140.dll'), (Join-Path $crt 'vcruntime140_1.dll') -Destination (Join-Path $stage 'vc-runtime')

& (Join-Path $PSScriptRoot 'package-windows-installer.ps1')
$installer = Join-Path $dist "GetNotic-$version-windows-x86_64-setup.exe"
if (-not (Test-Path -LiteralPath $installer)) { throw "Installer was not created: $installer" }
Write-Output $installer
