# Run only on the disposable hosted Windows machine. Exercise the installer,
# the installed Slint executable, queue initialization and a second launch.
$ErrorActionPreference = 'Stop'
$installer = @(Get-ChildItem "$env:RUNNER_TEMP/package/*.exe")
if ($installer.Count -ne 1) { throw 'Expected one NSIS package' }
$dir = Join-Path $env:RUNNER_TEMP 'BodoDownload Dev'
$install = Start-Process -FilePath $installer[0].FullName -ArgumentList "/S /D=$dir" -PassThru
if (!$install.WaitForExit(120000) -or $install.ExitCode -ne 0) { throw 'Silent test installation failed' }
$exe = Join-Path $dir 'bododownload-dev.exe'
if (!(Test-Path $exe)) { throw 'Development binary missing after installation' }
$state = Join-Path $env:LOCALAPPDATA 'com.bododownload.client.dev'
if (Test-Path "$env:LOCALAPPDATA/com.bododownload.client/queue.lock") { throw 'Unexpected stable profile' }
$env:SLINT_BACKEND = 'winit-software'
$app = Start-Process -FilePath $exe -PassThru
try {
    for ($i = 0; $i -lt 60; ++$i) {
        Start-Sleep -Seconds 1
        $app.Refresh()
        if ($app.HasExited) { throw "Slint exited early with code $($app.ExitCode)" }
        if ($app.MainWindowHandle -ne 0 -and $app.Responding -and (Test-Path "$state/queue.lock")) { break }
    }
    if ($app.MainWindowHandle -eq 0 -or !$app.Responding) { throw 'No responsive Slint window' }
    if (!(Test-Path "$state/slint-import-v1.json")) { throw 'Development profile was not initialized' }
    $other = Start-Process -FilePath $exe -PassThru
    if (!$other.WaitForExit(15000) -or $other.ExitCode -ne 0) { throw 'Second launch did not forward' }
    $app.Refresh()
    if ($app.HasExited -or !$app.Responding) { throw 'First window did not survive second launch' }
    if (Test-Path "$env:LOCALAPPDATA/com.bododownload.client/queue.lock") { throw 'Opened stable profile' }
    Write-Host "Verified installed Slint window, isolated storage and second launch"
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id -Force }
}

# Exercise the same NSIS handoff used by the updater on an existing install.
# A repeat install also proves the updater flags skip the reinstall dialog.
if (!$app.WaitForExit(15000)) { throw 'First process did not exit before update' }
$marker = Join-Path $state 'dev-update-smoke.txt'
Set-Content -LiteralPath $marker -Value 'keep'
$stagedDir = Join-Path $state "dev-updates/$env:GITHUB_RUN_NUMBER"
New-Item -Path $stagedDir -ItemType Directory -Force | Out-Null
$staged = Join-Path $stagedDir 'BodoDownload-Dev-setup.exe'
Copy-Item $installer[0].FullName $staged
$update = Start-Process -FilePath $staged -ArgumentList '/UPDATE /P /R' -PassThru
if (!$update.WaitForExit(120000) -or $update.ExitCode -ne 0) { throw 'Dev update installer failed' }
$restarted = $null
try {
    for ($i = 0; $i -lt 60; ++$i) {
        Start-Sleep -Seconds 1
        $restarted = Get-Process -Name 'bododownload-dev' -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -eq $exe } | Select-Object -First 1
        if ($restarted -and $restarted.MainWindowHandle -ne 0 -and $restarted.Responding) { break }
    }
    if (!$restarted -or $restarted.MainWindowHandle -eq 0 -or !$restarted.Responding) {
        throw 'Dev update did not reopen a responsive window at the existing install path'
    }
    if ((Get-Content -LiteralPath $marker -Raw).Trim() -ne 'keep') { throw 'Dev profile lost on update' }
    if (Test-Path "$env:LOCALAPPDATA/com.bododownload.client/queue.lock") { throw 'Update opened stable profile' }
    Write-Host 'Verified NSIS update, Dev profile preservation and automatic relaunch'
} finally {
    if ($restarted -and !$restarted.HasExited) { Stop-Process -Id $restarted.Id -Force }
}
