<#
.SYNOPSIS
Signs Windows files with ByBodo's Authenticode certificate through Azure Artifact Signing.

.DESCRIPTION
Tauri calls this as its bundle.windows.signCommand for every file it signs: the app's .exe before
bundling, then the NSIS installer and its uninstaller (docs/release.md). SignTool from the Windows
SDK signs with Microsoft's Artifact Signing dlib, which takes a short-lived certificate from the
account for each signature; an RFC 3161 timestamp keeps the signature valid after that certificate
expires. A file that already carries a valid signature is left as it is. Any failure stops the
build, so a release never ships half signed.

Ported from BodoVPN's tool/sign_windows.ps1, with the same pins: the dlib and the .NET 8 runtime it
needs are pinned by hash and cached, and one mismatch stops the script before anything is signed.

The signing profile grants access to an Entra identity federated to GitHub Actions on main.
The dlib uses WorkloadIdentityCredential and a fresh OIDC token for each invocation.

.PARAMETER Path
Files to sign, or folders whose .exe and .dll files (in every subfolder) are signed.

.PARAMETER Cache
Where the dlib and the runtime are kept during the job (default: RUNNER_TEMP, else the temp folder).
#>
[CmdletBinding(PositionalBinding = $false)]
param(
  [Parameter(Mandatory = $true)][string[]]$Path,
  [string]$Cache = (Join-Path ($env:RUNNER_TEMP ?? [IO.Path]::GetTempPath()) 'bododownload-signing')
)
$ErrorActionPreference = 'Stop'

if ($env:GITHUB_REPOSITORY -ne 'BodoDownload/bododownload' -or $env:GITHUB_REF -ne 'refs/heads/main') {
  throw 'Windows signing requires the BodoDownload release workflow on main.'
}
$missing = @('ARTIFACT_SIGNING_ENDPOINT', 'ARTIFACT_SIGNING_ACCOUNT', 'ARTIFACT_SIGNING_PROFILE',
  'AZURE_TENANT_ID', 'AZURE_CLIENT_ID', 'ACTIONS_ID_TOKEN_REQUEST_URL', 'ACTIONS_ID_TOKEN_REQUEST_TOKEN') |
  Where-Object { -not [Environment]::GetEnvironmentVariable($_) }
if ($missing) { throw "Windows signing needs $($missing -join ', ')" }

$pins = @(
  @{ name = 'microsoft.artifactsigning.client.1.0.146.nupkg'; algorithm = 'SHA256'
    hash = '7761e5d8f31e54b764da21d33cd8b0a2940e1b05526c7dfcb5e94b0431426f70'
    url = 'https://api.nuget.org/v3-flatcontainer/microsoft.artifactsigning.client/1.0.146/microsoft.artifactsigning.client.1.0.146.nupkg' },
  @{ name = 'dotnet-runtime-8.0.32-win-x64.zip'; algorithm = 'SHA512'
    hash = 'f0349e793d8081c682c01d736db695c9c1ec268c6173648913543db219e44cbf2e952c7ef94fc37946b0f2bb95ca1898d972a43591b8e44d5a1659f4911904c0'
    url = 'https://builds.dotnet.microsoft.com/dotnet/Runtime/8.0.32/dotnet-runtime-8.0.32-win-x64.zip' }
)

New-Item -ItemType Directory -Force $Cache | Out-Null
$unpacked = @{}
foreach ($pin in $pins) {
  $file = Join-Path $Cache $pin.name
  if (-not (Test-Path $file) -or (Get-FileHash $file -Algorithm $pin.algorithm).Hash -ne $pin.hash) {
    Invoke-WebRequest -Uri $pin.url -OutFile $file
  }
  $actual = (Get-FileHash $file -Algorithm $pin.algorithm).Hash
  if ($actual -ne $pin.hash) { throw "$($pin.name): $($pin.algorithm) $actual, pinned $($pin.hash)" }
  $dir = Join-Path $Cache ([IO.Path]::GetFileNameWithoutExtension($pin.name))
  if (-not (Test-Path $dir)) {
    $zip = "$file.zip"
    Copy-Item $file $zip -Force
    Expand-Archive $zip -DestinationPath $dir -Force
    Remove-Item $zip
  }
  $unpacked[$pin.name] = $dir
}
$dlib = Join-Path $unpacked[$pins[0].name] 'bin\x64\Azure.CodeSigning.Dlib.dll'
# The dlib runs on .NET 8 (x64, as SignTool is); on an Arm64 runner the x64 root has its own name.
$env:DOTNET_ROOT = $unpacked[$pins[1].name]
$env:DOTNET_ROOT_X64 = $unpacked[$pins[1].name]

$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
  Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $signtool) { throw 'SignTool is missing: install the Windows SDK' }

$metadata = Join-Path $Cache 'metadata.json'
@{ Endpoint = $env:ARTIFACT_SIGNING_ENDPOINT; CodeSigningAccountName = $env:ARTIFACT_SIGNING_ACCOUNT
  CertificateProfileName = $env:ARTIFACT_SIGNING_PROFILE
  ExcludeCredentials = @('EnvironmentCredential', 'ManagedIdentityCredential', 'SharedTokenCacheCredential',
    'VisualStudioCredential', 'VisualStudioCodeCredential', 'AzureCliCredential', 'AzurePowerShellCredential',
    'AzureDeveloperCliCredential', 'InteractiveBrowserCredential')
} | ConvertTo-Json | Set-Content $metadata

$files = foreach ($item in $Path) {
  if (Test-Path $item -PathType Container) {
    Get-ChildItem $item -Recurse -File -Include *.exe, *.dll
  } else {
    Get-Item $item
  }
}
$unsigned = @($files |
    Where-Object { (Get-AuthenticodeSignature $_.FullName).Status -ne 'Valid' })
if (-not $unsigned) {
  Write-Output 'Nothing to sign: every file already carries a valid signature'
  return
}

# The Rust build can outlive the five-minute GitHub token. Request one only now.
$tokenFile = Join-Path $Cache ([IO.Path]::GetRandomFileName())
try {
  $uri = "$env:ACTIONS_ID_TOKEN_REQUEST_URL&audience=api://AzureADTokenExchange"
  $token = Invoke-RestMethod -Uri $uri -Headers @{ Authorization = "Bearer $env:ACTIONS_ID_TOKEN_REQUEST_TOKEN" }
  if (-not $token.value) { throw 'GitHub did not issue an OIDC token.' }
  Write-Host "::add-mask::$($token.value)"
  [IO.File]::WriteAllText($tokenFile, $token.value)
  $env:AZURE_FEDERATED_TOKEN_FILE = $tokenFile
  & $signtool.FullName sign /v /fd SHA256 /tr 'http://timestamp.acs.microsoft.com' /td SHA256 `
    /dlib $dlib /dmdf $metadata @($unsigned.FullName)
  if ($LASTEXITCODE -ne 0) { throw "signtool exited $LASTEXITCODE" }
} finally {
  [IO.File]::Delete($tokenFile)
  Remove-Item Env:AZURE_FEDERATED_TOKEN_FILE -ErrorAction SilentlyContinue
}
foreach ($file in $unsigned) {
  $status = (Get-AuthenticodeSignature $file.FullName).Status
  if ($status -ne 'Valid') { throw "$($file.Name): the signature reads $status" }
}
Write-Output "Signed $($unsigned.Count) file(s) with $env:ARTIFACT_SIGNING_ACCOUNT/$env:ARTIFACT_SIGNING_PROFILE"
