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
    # A fresh launch may win the race with a background update. The installer
    # must defer without invoking Restart Manager's forced shutdown.
    if (!(Test-Path "$state/instance.lock")) { throw 'No Dev instance lock' }
    $busy = Start-Process -FilePath $installer[0].FullName -ArgumentList '/UPDATE /S' -PassThru
    if (!$busy.WaitForExit(30000) -or $busy.ExitCode -eq 0) { throw 'Silent update did not defer on a busy profile' }
    $app.Refresh()
    if ($app.HasExited -or !$app.Responding) { throw 'Silent update interrupted a running app' }
    Write-Host 'Verified silent NSIS update leaves an active Dev profile alone'
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id -Force }
}

# Exercise the same NSIS handoff used by the updater on an existing install.
if (!$app.WaitForExit(15000)) { throw 'First process did not exit before update' }
$marker = Join-Path $state 'dev-update-smoke.txt'
Set-Content -LiteralPath $marker -Value 'keep'
# Mark the disposable copy so a no-op reinstall cannot pass as an upgrade.
$expectedHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
[System.IO.File]::AppendAllText($exe, 'previous build')
$stagedDir = Join-Path $state "dev-updates/$env:GITHUB_RUN_NUMBER"
New-Item -Path $stagedDir -ItemType Directory -Force | Out-Null
$staged = Join-Path $stagedDir 'BodoDownload-Dev-setup.exe'
Copy-Item $installer[0].FullName $staged
$update = Start-Process -FilePath $staged -ArgumentList '/UPDATE /S' -PassThru
for ($i = 0; $i -lt 600; ++$i) {
    if ($update.WaitForExit(200)) { break }
    $update.Refresh()
    if (!$update.HasExited -and $update.MainWindowHandle -ne 0) { throw 'Silent update showed an installer window' }
}
if (!$update.HasExited -or $update.ExitCode -ne 0) { throw 'Dev update installer failed' }
if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $expectedHash) {
    throw 'Silent update did not replace the binary in the existing installation'
}
Start-Sleep -Seconds 2
if (Get-Process -Name 'bododownload-dev' -ErrorAction SilentlyContinue) {
    throw 'Silent update unexpectedly relaunched the app'
}
if ((Get-Content -LiteralPath $marker -Raw).Trim() -ne 'keep') { throw 'Dev profile lost on update' }
$restarted = Start-Process -FilePath $exe -PassThru
try {
    for ($i = 0; $i -lt 60; ++$i) {
        Start-Sleep -Seconds 1
        $restarted.Refresh()
        if ($restarted.HasExited) { throw "Updated app exited early with code $($restarted.ExitCode)" }
        if ($restarted.MainWindowHandle -ne 0 -and $restarted.Responding) { break }
    }
    if ($restarted.MainWindowHandle -eq 0 -or !$restarted.Responding) {
        throw 'Manual launch after update did not open a responsive window'
    }
    if ((Get-Content -LiteralPath $marker -Raw).Trim() -ne 'keep') { throw 'Dev profile lost on update' }
    if (Test-Path "$env:LOCALAPPDATA/com.bododownload.client/queue.lock") { throw 'Update opened stable profile' }
    Write-Host 'Verified silent NSIS update, Dev profile preservation, no automatic relaunch and manual startup'
} finally {
    if (!$restarted.HasExited) { Stop-Process -Id $restarted.Id -Force }
}
