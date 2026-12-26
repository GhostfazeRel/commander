# Installs commander-server on a Windows machine, so that Commander on your own PC can control Arma servers there.
# It starts with the machine, before anyone logs in, and runs without administrator rights. Run this again to update it.
# Needs PowerShell as administrator, only for this installation.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue" # the progress bar makes downloads very slow
$me = [Security.Principal.WindowsIdentity]::GetCurrent()
if (-not ([Security.Principal.WindowsPrincipal]$me).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Please open PowerShell as administrator and run this again."
}
$dir = Join-Path $env:LOCALAPPDATA "Programs\commander-server"
$exe = Join-Path $dir "commander-server.exe"
New-Item -ItemType Directory -Force $dir | Out-Null
if ($env:COMMANDER_SERVER_FILE) { Copy-Item $env:COMMANDER_SERVER_FILE "$exe.new" } # for tests
else { Invoke-WebRequest -UseBasicParsing -OutFile "$exe.new" "https://github.com/GhostfazeRel/commander/releases/latest/download/commander-server-windows-x86_64.exe" }
# Only commander-server itself: Arma servers keep running.
Get-Process commander-server -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force -PassThru | Wait-Process
Move-Item -Force "$exe.new" $exe
# S4U: runs without anyone being logged in, and without storing a password.
$task = @{
    TaskName  = "commander-server"
    Action    = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $dir
    Trigger   = New-ScheduledTaskTrigger -AtStartup
    Principal = New-ScheduledTaskPrincipal -UserId $me.Name -LogonType S4U -RunLevel Limited
    Settings  = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1)
}
Register-ScheduledTask @task -Force | Out-Null
Remove-NetFirewallRule -Name "commander-server" -ErrorAction SilentlyContinue
New-NetFirewallRule -Name "commander-server" -DisplayName "commander-server" -Direction Inbound -Action Allow -Protocol TCP -LocalPort 8792 -Program $exe | Out-Null
Start-ScheduledTask "commander-server"
Start-Sleep 3
if (-not (Get-Process commander-server -ErrorAction SilentlyContinue)) { throw "commander-server didn't start. Look for commander-server in the Task Scheduler." }
Write-Host "commander-server is installed and starts with this machine. Its port, TCP 8792, is open in the Windows firewall."
Write-Host "Players need the Arma server's port too, UDP 2001. Open it there as well."
& $exe code
Write-Host "`nFor a new code later, run: & `"$exe`" code"
