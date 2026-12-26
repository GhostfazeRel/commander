# Installs commander-server on a Windows machine, so that Commander on your own PC can control Arma servers there.
# It starts with the machine, before anyone logs in, as Windows' own "Local Service" account, which has few rights.
# Run this again to update it. Needs PowerShell as administrator, only for this installation.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue" # the progress bar makes downloads very slow
$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Please open PowerShell as administrator and run this again."
}
# The program that runs, its settings and new Arma servers. Local Service may write here, because the program updates itself.
$data = Join-Path $env:ProgramData "commander-server"
$exe = Join-Path $data "commander-server.exe"
# For the administrator: a copy that Local Service can't change, only to show codes.
$tools = Join-Path $env:ProgramFiles "commander-server"
New-Item -ItemType Directory -Force $data, $tools | Out-Null

function Protect($folder, $rights) {
    # Any user may make folders in ProgramData, so take over one that was there already.
    foreach ($do in @("/setowner", "*S-1-5-32-544"), @("/reset"), (@("/inheritance:r", "/grant:r") + $rights)) {
        & icacls $folder @do /Q | Out-Null
        if ($LASTEXITCODE) { throw "Can't protect the folder $folder" }
    }
}
$admins = "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F" # Administrators and System
Protect $data ($admins + "*S-1-5-19:(OI)(CI)M")            # and Local Service

if ($env:COMMANDER_SERVER_FILE) { Copy-Item $env:COMMANDER_SERVER_FILE "$tools\new.exe" } # for tests
else { Invoke-WebRequest -UseBasicParsing -OutFile "$tools\new.exe" "https://github.com/GhostfazeRel/commander/releases/latest/download/commander-server-windows-x86_64.exe" }
# Only commander-server itself: Arma servers keep running.
Get-Process commander-server -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force -PassThru | Wait-Process
Copy-Item -Force "$tools\new.exe" $exe
Move-Item -Force "$tools\new.exe" "$tools\commander-server.exe"
# Both use the same settings folder.
$settings = "@set APPDATA=$data", "@set USERPROFILE=$data"
Set-Content -Encoding Ascii "$tools\run.cmd" ($settings + "@`"$exe`" %*")
Set-Content -Encoding Ascii "$tools\commander-server.cmd" ($settings + "@`"$tools\commander-server.exe`" %*")

$task = @{
    TaskName  = "commander-server"
    Action    = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\cmd.exe" -Argument "/c `"$tools\run.cmd`"" -WorkingDirectory $data
    Trigger   = New-ScheduledTaskTrigger -AtStartup
    Principal = New-ScheduledTaskPrincipal -UserId "S-1-5-19" -LogonType ServiceAccount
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
& "$tools\commander-server.cmd" code
Write-Host "`nFor a new code later, run: & `"$tools\commander-server.cmd`" code"
