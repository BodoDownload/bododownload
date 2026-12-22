# Update a real install of the live release to this build, the way its own updater does.
# The live app starts a download, stops halfway, and the new app has to finish that same file.
# Only for a throwaway machine: it installs the app and writes to the user's Downloads folder.
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Run this only on a GitHub-hosted runner.' }

$work = Join-Path $env:RUNNER_TEMP 'update-check'
$state = Join-Path $env:LOCALAPPDATA 'com.bododownload.client'
$journal = Join-Path $state 'queue.json'
$downloads = Join-Path $env:USERPROFILE 'Downloads'
$size = 48000000
$env:SLINT_BACKEND = 'winit-software'
New-Item -ItemType Directory -Force $work, $state, $downloads | Out-Null

function Wait-Until([string]$What, [int]$Seconds, [scriptblock]$Test) {
  for ($i = 0; $i -lt $Seconds * 2; $i++) {
    if (& $Test) { return }
    Start-Sleep -Milliseconds 500
  }
  if (Test-Path $journal) { Write-Host (Get-Content -Raw $journal) }
  Get-Process bododownload -ErrorAction Ignore | Format-Table Id, Path, StartTime | Out-String | Write-Host
  throw "Timed out: $What"
}
# The app replaces its queue file while this reads it, so share it for deletion too.
function Get-Record {
  try {
    $stream = [IO.File]::Open($journal, 'Open', 'Read', 'ReadWrite, Delete')
    try { $text = [IO.StreamReader]::new($stream).ReadToEnd() } finally { $stream.Dispose() }
    ($text | ConvertFrom-Json).downloads[0]
  } catch [IO.IOException] { $null }
}
# Start-Process -Wait would also wait for the app that setup opens.
function Install([string]$Path, [string[]]$Arguments) {
  $process = Start-Process $Path -ArgumentList $Arguments -PassThru
  if (!$process.WaitForExit(120000) -or $process.ExitCode) { throw "$Path failed: $($process.ExitCode)" }
}

gh release download --repo $env:GITHUB_REPOSITORY --pattern 'BodoDownload-windows-x64-setup.exe' --dir $work
if ($LASTEXITCODE) { throw 'Could not download the live installer.' }
$live = Join-Path $work 'BodoDownload-windows-x64-setup.exe'
$old = (Get-Item $live).VersionInfo.ProductVersion
Write-Output "Updating $old to $Version"

$server = Start-Process node -ArgumentList (Join-Path $PSScriptRoot 'range-server.mjs'), $work, $size -PassThru -NoNewWindow
try {
  Wait-Until 'the file server' 15 { Test-Path "$work\server.json" }
  $file = Get-Content -Raw "$work\server.json" | ConvertFrom-Json
  # The app saves the resolved folder, which Windows spells with \\?\ in front.
  @{ version = 1; downloads = @(@{
      download = @{
        id = '22222222-2222-4222-8222-222222222222'; url = $file.url; fileName = 'trail-map.zip'
        directory = "\\?\$downloads"; state = 'queued'; bytesWritten = 0; totalBytes = $null; speedBps = 0
        connections = 0; error = $null; segments = @()
      }
      queue_order = 0; requested_connections = 4; validator = $null; ready_to_publish = $false
    }) } | ConvertTo-Json -Depth 6 | Set-Content -Encoding utf8NoBOM $journal

  Install $live '/S'
  $exe = Get-ChildItem "$env:LOCALAPPDATA\BodoDownload\bododownload.exe", "$env:LOCALAPPDATA\Programs\BodoDownload\bododownload.exe" -ErrorAction Ignore | Select-Object -First 1
  if (!$exe) { throw 'The live release did not install.' }
  $app = Start-Process $exe.FullName -PassThru
  Wait-Until 'the live release saving part of the file' 60 { (Get-Record).download.bytesWritten -gt 4000000 }
  $app | Stop-Process -Force
  $app.WaitForExit()

  # A clean quit saves this. Killing the app leaves the download marked as running.
  $queue = Get-Content -Raw $journal | ConvertFrom-Json
  $queue.downloads[0].download.state = 'paused'
  $queue.downloads[0] | Add-Member -Force resume_on_open $true
  $queue | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8NoBOM $journal
  $saved = $queue.downloads[0].download.bytesWritten
  New-Item "$work\fast" | Out-Null

  # The updater in the live release passes these, and /R opens the new version.
  Install $Setup '/P', '/R', '/UPDATE', '/ARGS'
  $installed = (Get-Item $exe.FullName).VersionInfo.ProductVersion
  if ($installed -notlike "$Version*") { throw "Found $installed after the update." }
  Wait-Until 'the new version opening' 30 { Get-Process bododownload -ErrorAction Ignore }
  Wait-Until 'the new version finishing the file' 60 { (Get-Record).download.state -eq 'completed' }
  $done = @(Get-ChildItem $downloads -Recurse -Filter 'trail-map*.zip')
  if ($done.Count -ne 1 -or (Get-FileHash $done[0].FullName).Hash -ne $file.sha256) { throw "The finished file is wrong: $($done.FullName)" }
  Start-Sleep 3
  if (!(Get-Process bododownload -ErrorAction Ignore)) { throw 'The new version did not stay open.' }
  if (Test-Path "$state\crash.log") { throw (Get-Content -Raw "$state\crash.log") }
  Write-Output "Updated $old to $installed. It continued from $saved bytes and finished the file intact."
} finally {
  Get-Process bododownload -ErrorAction Ignore | Stop-Process -Force
  $server | Stop-Process -Force -ErrorAction Ignore
}
