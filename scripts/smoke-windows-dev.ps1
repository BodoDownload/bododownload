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

function Wait-DevWindow([System.Diagnostics.Process]$app) {
    for ($i = 0; $i -lt 60; ++$i) {
        Start-Sleep -Seconds 1
        $app.Refresh()
        if ($app.HasExited) { throw "Slint exited early with code $($app.ExitCode)" }
        if ($app.MainWindowHandle -ne 0 -and $app.Responding -and (Test-Path "$state/queue.lock")) { break }
    }
    if ($app.MainWindowHandle -eq 0 -or !$app.Responding) { throw 'No responsive Slint window' }
    if (!(Test-Path "$state/queue.lock") -or !(Test-Path "$state/slint-import-v1.json")) {
        throw 'Development queue was not initialized'
    }
    if (Test-Path "$env:LOCALAPPDATA/com.bododownload.client/queue.lock") { throw 'Opened stable profile' }
}

$app = Start-Process -FilePath $exe -PassThru
try {
    Wait-DevWindow $app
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

if (!$app.WaitForExit(15000)) { throw 'First process did not exit before update' }

# Reproduce the interval after instance.lock is released while the executable
# is still mapped. The native host uses the same image without taking the lock
# and exits cleanly when the browser closes its input.
function Start-BrowserHost {
    $start = [System.Diagnostics.ProcessStartInfo]::new($exe, 'chrome-extension://kkeibjlcjfamjfmbkabdkfihmlebfkjc/')
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    return [System.Diagnostics.Process]::Start($start)
}

function Start-OverlappingUpdate([string]$setup) {
    $helper = Start-BrowserHost
    try {
        $setupProcess = Start-Process -FilePath $setup -ArgumentList '/UPDATE /S' -PassThru
        # Synchronize with PREINSTALL instead of guessing how long setup takes.
        $locked = $false
        for ($i = 0; $i -lt 1000; ++$i) {
            if ($setupProcess.HasExited) { throw 'Setup exited before the old image was released' }
            try {
                [IO.File]::OpenRead("$state/instance.lock").Dispose()
            } catch [IO.IOException] {
                if (($_.Exception.HResult -band 0xffff) -ne 32) { throw }
                $locked = $true
                break
            }
            Start-Sleep -Milliseconds 20
        }
        if (!$locked) { throw 'Setup never acquired the Dev profile lock' }
        if ($setupProcess.WaitForExit(500)) { throw 'Setup failed to wait for the old image' }
        if ($helper.HasExited) { throw 'Browser host exited before being released' }
    } finally {
        $helper.StandardInput.Close()
        if (!$helper.WaitForExit(5000) -or $helper.ExitCode -ne 0) { throw 'Browser host did not exit cleanly' }
    }
    return $setupProcess
}

# A browser host stays open while someone decides on a download. Setup gives up
# without closing it. A requested restart must still bring the app back.
$helper = Start-BrowserHost
$reopened = @()
try {
    $deferred = Start-Process -FilePath $installer[0].FullName -ArgumentList '/UPDATE /S /R' -PassThru
    if (!$deferred.WaitForExit(30000) -or $deferred.ExitCode -eq 0) { throw 'Silent update did not defer to a browser host' }
    if ($helper.HasExited) { throw 'Silent update closed the browser host' }
    for ($i = 0; $i -lt 100; ++$i) {
        $reopened = @(Get-Process -Name 'bododownload-dev' -ErrorAction SilentlyContinue | Where-Object Id -ne $helper.Id)
        if ($reopened.Count -gt 0) { break }
        Start-Sleep -Milliseconds 200
    }
    if ($reopened.Count -ne 1 -or $reopened[0].Path -ne $exe) { throw 'A deferred /R did not reopen the installed app' }
    Wait-DevWindow $reopened[0]
    Write-Host 'Verified a deferred restart reopens the installed app'
} finally {
    $helper.StandardInput.Close()
    if (!$helper.WaitForExit(5000)) { Stop-Process -Id $helper.Id -Force }
    foreach ($process in $reopened) {
        if (!$process.HasExited) { Stop-Process -Id $process.Id -Force }
        if (!$process.WaitForExit(15000)) { throw 'Reopened process did not exit' }
    }
}

$marker = Join-Path $state 'dev-update-smoke.txt'
Set-Content -LiteralPath $marker -Value 'keep'
$expectedHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
$stagedDir = Join-Path $state "dev-updates/$env:GITHUB_RUN_NUMBER"
$staged = Join-Path $stagedDir 'BodoDownload-Dev-setup.exe'
foreach ($restart in $false, $true) {
    # Mark the disposable copy so a no-op reinstall cannot pass as an upgrade.
    [IO.File]::AppendAllText($exe, 'previous build')
    New-Item -Path $stagedDir -ItemType Directory -Force | Out-Null
    Copy-Item $installer[0].FullName $staged -Force
    $update = if ($restart) {
        Start-Process -FilePath $staged -ArgumentList '/UPDATE /S /R' -PassThru
    } else {
        Start-OverlappingUpdate $staged
    }
    for ($i = 0; $i -lt 600; ++$i) {
        if ($update.WaitForExit(200)) { break }
        $update.Refresh()
        if (!$update.HasExited -and $update.MainWindowHandle -ne 0) { throw 'Silent update showed an installer window' }
    }
    if (!$update.HasExited -or $update.ExitCode -ne 0) { throw "Dev update failed (restart=$restart, exit=$($update.ExitCode))" }
    if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $expectedHash) {
        throw 'Silent update did not replace the binary in the existing installation'
    }
    if ($restart) {
        for ($i = 0; $i -lt 100; ++$i) {
            $started = @(Get-Process -Name 'bododownload-dev' -ErrorAction SilentlyContinue)
            if ($started.Count -gt 0) { break }
            Start-Sleep -Milliseconds 200
        }
        if ($started.Count -ne 1 -or $started[0].Path -ne $exe) { throw '/R did not relaunch the installed app' }
        $restarted = $started[0]
    } else {
        Start-Sleep -Seconds 2
        if (Get-Process -Name 'bododownload-dev' -ErrorAction SilentlyContinue) {
            throw 'Silent update unexpectedly relaunched the app'
        }
        $restarted = Start-Process -FilePath $exe -PassThru
    }
    try {
        Wait-DevWindow $restarted
        if ((Get-Content -LiteralPath $marker -Raw).Trim() -ne 'keep') { throw 'Dev profile lost on update' }
        Write-Host "Verified silent upgrade, profile preservation and responsive launch (automatic restart=$restart)"
    } finally {
        if (!$restarted.HasExited) { Stop-Process -Id $restarted.Id -Force }
        if (!$restarted.WaitForExit(15000)) { throw 'Updated process did not exit' }
    }
}
