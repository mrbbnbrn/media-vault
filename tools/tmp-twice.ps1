$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path 'target\debug\MediaVault.exe').Path
$log = 'target\debug\data\diagnostics.log'
$bad = 0
function Check([bool]$ok, [string]$what) { if ($ok) { "good  $what" } else { "BAD   $what"; $script:bad++ } }
$a = Start-Process $exe -PassThru
Start-Sleep 20
Check (-not $a.HasExited) 'the first one runs'
$t0 = Get-Date
$b = Start-Process $exe -PassThru; $null = $b.Handle
$null = $b.WaitForExit(20000)
Check ($b.HasExited -and $b.ExitCode -eq 0) "the second one ended after $([int]((Get-Date) - $t0).TotalMilliseconds) ms"
Check (-not $a.HasExited) 'the first one still runs'
Check ([bool](Select-String -Path $log -Pattern 'started a second time' -Quiet)) 'and came to the front'
Check ([bool](Select-String -Path $log -Pattern 'panic key: Ctrl\+Shift\+L$' -Quiet)) 'it has the panic key'
$a.Refresh(); "window: $($a.MainWindowHandle)"
$null = $a.CloseMainWindow()
$c = Start-Process $exe -PassThru
$null = $a.WaitForExit(30000)
Start-Sleep 12
Check ($a.HasExited -and -not $c.HasExited) 'closed and started at once: the new one runs'
Stop-Process -Id $c.Id -Force
Start-Sleep 2
$d = Start-Process $exe -PassThru
Start-Sleep 12
Check (-not $d.HasExited) 'after a hard end it starts again'
Stop-Process -Id $d.Id -Force
Get-Content $log
if ($bad) { exit 1 }
exit 0
