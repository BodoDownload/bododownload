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
