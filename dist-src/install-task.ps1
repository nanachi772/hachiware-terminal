# install-task.ps1 - register / remove the logon task that starts the HACHIWARE host (spec 3.24 + 3.13).
# ASCII only on purpose (Windows PowerShell 5.1 misreads UTF-8 without BOM).
#
#   .\install-task.ps1              register the task "HachiwareHost" (runs at YOUR logon, hidden, no admin needed)
#   .\install-task.ps1 -DryRun      only print what would be registered (changes nothing)
#   .\install-task.ps1 -Remove      remove the task (does not touch your data in %LOCALAPPDATA%\hachiware)
#   .\install-task.ps1 -Start       also start the host right now
# The folder holding this script must also hold hachiware-host.exe (use the whole distribution folder, do not move single files).
param(
  [switch]$Remove,
  [switch]$DryRun,
  [switch]$Start,
  [string]$TaskName = 'HachiwareHost',
  [string]$InstallDir = $PSScriptRoot
)
$ErrorActionPreference = 'Stop'
$hostExe = Join-Path $InstallDir 'hachiware-host.exe'
$user = "$env:USERDOMAIN\$env:USERNAME"

if ($Remove) {
  if ($DryRun) { Write-Output "DRYRUN remove task $TaskName"; exit 0 }
  if (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue) {
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Output "removed task $TaskName"
  } else { Write-Output "task $TaskName is not registered" }
  exit 0
}

if (-not (Test-Path $hostExe)) { Write-Error "hachiware-host.exe not found in $InstallDir"; exit 1 }
# Start-Process -WindowStyle Hidden keeps the console-subsystem host from showing a window; the host itself keeps running after this shell ends.
$hostQ = $hostExe.Replace("'", "''")   # a ' in the path would end the single-quoted string inside -Command
$arg = "-NoProfile -NonInteractive -WindowStyle Hidden -Command `"Start-Process -WindowStyle Hidden -FilePath '$hostQ'`""
if ($DryRun) {
  Write-Output "DRYRUN register task $TaskName"
  Write-Output "DRYRUN trigger  at logon of $user"
  Write-Output "DRYRUN action   powershell.exe $arg"
  Write-Output "DRYRUN run as   $user (limited, interactive only)"
  exit 0
}
$action    = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $arg
$trigger   = New-ScheduledTaskTrigger -AtLogOn -User $user
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
$settings  = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
Write-Output "registered task $TaskName (starts the host at logon of $user)"
if ($Start) { Start-Process -WindowStyle Hidden -FilePath $hostExe; Write-Output "host started" }
