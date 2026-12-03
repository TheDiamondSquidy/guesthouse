# Registers take-over-display.ps1 to run at each logon, for the installer to call once. Runs as an administrator.
# It runs for whoever logs on, as the users' group, S-1-5-32-545 in every language.
# Usage: install-take-over.ps1 FOLDER WIDTH HEIGHT HZ
param([string]$Folder, [int]$Width, [int]$Height, [int]$Hz)
$taskName = 'guesthouse-display'
$script = Join-Path $Folder 'take-over-display.ps1'
$arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$script`" $Width $Height $Hz"
$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $arguments
$trigger = New-ScheduledTaskTrigger -AtLogOn
$users = (New-Object System.Security.Principal.SecurityIdentifier 'S-1-5-32-545').Translate([System.Security.Principal.NTAccount]).Value
$principal = New-ScheduledTaskPrincipal -GroupId $users
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Force | Out-Null
"registered $taskName for whoever logs on"
