# Installs Commander for this Windows user, adds it to the Start menu and opens it.
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue" # the progress bar makes downloads very slow
$dir = Join-Path $env:LOCALAPPDATA "Programs\Commander"
$exe = Join-Path $dir "commander.exe"
New-Item -ItemType Directory -Force $dir | Out-Null
Invoke-WebRequest -UseBasicParsing -OutFile "$exe.new" "https://github.com/GhostfazeRel/commander/releases/latest/download/commander-windows-x86_64.exe"
Get-Process commander -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force -PassThru | Wait-Process
Move-Item -Force "$exe.new" $exe
$link = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path ([Environment]::GetFolderPath("Programs")) "Commander.lnk"))
$link.TargetPath = $exe
$link.WorkingDirectory = $dir
$link.Description = "Control panel for Arma Reforger servers"
$link.Save()
Start-Process $exe
Write-Host "Done. Commander is in your Start menu."
