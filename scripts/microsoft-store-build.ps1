<#
Bundle the already built Windows app with the offline WebView2 runtime. The signing
step supplies its release config. The verification step supplies its pinned 7-Zip.
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory, ParameterSetName = 'Bundle')][string]$ConfigPath,
  [Parameter(Mandatory, ParameterSetName = 'Verify')][string]$CheckDirectory
)
$ErrorActionPreference = 'Stop'
$output = Join-Path $env:RUNNER_TEMP 'out'
$installer = Join-Path $output "bododownload-$env:TAG-windows-x64-store-setup.exe"

if ($PSCmdlet.ParameterSetName -eq 'Bundle') {
  $config = Get-Content -Raw -LiteralPath $ConfigPath | ConvertFrom-Json -AsHashtable
  if (!$config.bundle.windows.signCommand -or $config.version -ne $env:VERSION) {
    throw 'The Store build needs the signed Windows release config for this version'
  }
  $config.bundle.windows.webviewInstallMode = @{ type = 'offlineInstaller' }
  $storeConfig = Join-Path $env:RUNNER_TEMP 'microsoft-store-config.json'
  $config | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8NoBOM $storeConfig

  # Both Tauri invocations use the same filename. Keep the direct installer intact.
  $directory = Join-Path $env:CARGO_TARGET_DIR "$env:TARGET/release/bundle/nsis"
  $direct = @(Get-ChildItem -LiteralPath $directory -File -Filter '*.exe')
  if ($direct.Count -ne 1) { throw 'Expected one direct NSIS installer before Store bundling' }
  $saved = Join-Path $env:RUNNER_TEMP 'direct-setup.exe'
  Move-Item -LiteralPath $direct[0].FullName -Destination $saved
  try {
    pnpm exec tauri bundle --ci --target $env:TARGET --bundles nsis --config $storeConfig
    if ($LASTEXITCODE -ne 0) { throw "Store bundling exited $LASTEXITCODE" }
    New-Item -ItemType Directory -Force $output | Out-Null
    Move-Item -LiteralPath $direct[0].FullName -Destination $installer
  } finally {
    New-Item -ItemType Directory -Force $directory | Out-Null
    Move-Item -LiteralPath $saved -Destination $direct[0].FullName -Force
  }
  return
}

$version = (Get-Item -LiteralPath $installer).VersionInfo.ProductVersion
if ($version -ne $env:VERSION -and $version -ne "$env:VERSION.0") {
  throw "Expected Store installer version $env:VERSION, got $version"
}
$payload = Join-Path $CheckDirectory 'store'
New-Item -ItemType Directory -Path $payload | Out-Null
$runtime = 'MicrosoftEdgeWebView2RuntimeInstaller.exe'
& (Join-Path $CheckDirectory '7z.exe') e -tNsis -r -y "-o$payload" $installer bododownload.exe $runtime
if ($LASTEXITCODE -ne 0) { throw 'Could not extract the offline Store installer' }
foreach ($file in @($installer, "$payload/bododownload.exe", "$payload/$runtime")) {
  if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing Store installer file $file" }
  $signature = Get-AuthenticodeSignature -LiteralPath $file
  if ($signature.Status -ne 'Valid') { throw "$file has signature status $($signature.Status)" }
  Write-Output "$file signed by $($signature.SignerCertificate.Subject)"
}
