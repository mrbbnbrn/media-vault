# The app updates itself on real Windows, the way Settings > About does it (app/src-tauri/src/update.rs):
# the running MediaVault.exe, the web engine it draws with and a file that is in use are the things
# no test on Linux can check. Used by .github/workflows/build.yml, after packaging.
#
#   pwsh tools/update-selftest.ps1 <release folder> <app zip>
#
# <release folder>: MediaVault.exe, vault-export.exe, WebView2\ and tools\ (target\release).
param([string]$Release, [string]$AppZip)
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) 'mv update test'   # a space on purpose
Remove-Item $root -Recurse -Force -ErrorAction Ignore
$app = "$root\Media Vault"
New-Item -ItemType Directory $app, "$root\parts\MediaVault", "$root\broken\MediaVault" | Out-Null
Copy-Item "$Release\MediaVault.exe", "$Release\vault-export.exe" $app
Copy-Item "$Release\WebView2", "$Release\tools" $app -Recurse
Copy-Item "$Release\WebView2", "$Release\tools" "$root\parts\MediaVault" -Recurse
Set-Content "$app\README.txt" 'an old readme'
Set-Content "$app\WebView2\only in the old engine.txt" 'x'
Set-Content "$app\tools\VERSION.txt" 'an old tool'
$AppZip = (Resolve-Path $AppZip).Path
$partsZip = "$root\MediaVault-parts.zip"
Push-Location "$root\parts"; 7z a -tzip -mx=1 $partsZip MediaVault | Out-Null; Pop-Location
# A MediaVault.exe that looks right and that Windows refuses to start (it asks for a Windows 99).
$bytes = [IO.File]::ReadAllBytes("$Release\MediaVault.exe")
$bytes[[BitConverter]::ToInt32($bytes, 0x3c) + 24 + 48] = 99
[IO.File]::WriteAllBytes("$root\broken\MediaVault\MediaVault.exe", $bytes)
Push-Location "$root\broken"; 7z a -tzip -mx=1 "$root\broken.zip" MediaVault | Out-Null; Pop-Location

$bad = 0
function Check([bool]$ok, [string]$what) {
  if ($ok) { "ok    $what" } else { "FAIL  $what"; $script:bad++ }
}
function Same([string]$a, [string]$b) { (Test-Path $a) -and (Test-Path $b) -and ((Get-FileHash $a).Hash -eq (Get-FileHash $b).Hash) }
function Version([string]$f) { if (Test-Path $f) { (Get-Content $f -Raw).Trim() } else { '' } }

# Start the app; it installs the zip, closes, starts again, and the second start writes the report.
function Update([string]$zip) {
  $env:MV_SELFTEST = '1'; $env:MV_SELFTEST_QUICK = '1'; $env:MV_SELFTEST_ENGINE = '1'
  $env:MV_SELFTEST_OUT = "$root\report.txt"; $env:MV_SELFTEST_UPDATE = $zip
  Remove-Item $env:MV_SELFTEST_OUT -ErrorAction Ignore
  $t0 = Get-Date
  Start-Process "$app\MediaVault.exe"
  while (-not (Test-Path $env:MV_SELFTEST_OUT) -and ((Get-Date) - $t0).TotalSeconds -lt 240) { Start-Sleep -Milliseconds 500 }
  Start-Sleep 2
  $script:report = if (Test-Path $env:MV_SELFTEST_OUT) { Get-Content $env:MV_SELFTEST_OUT -Raw } else { 'no report' }
  "      ($([int]((Get-Date) - $t0).TotalSeconds) s) " + ($script:report.Trim() -replace "`r?`n", ' | ')
  # The copy that did the swap watches the app for 6 seconds.
  for ($i = 0; $i -lt 60 -and (Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($app) }); $i++) { Start-Sleep -Milliseconds 500 }
  Check (-not (Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($app) })) 'every process of the app has ended'
  Check (-not ((Test-Path "$app\update-files\plan.json") -or (Test-Path "$app\update-files\old") -or (Test-Path "$app\update-files\new"))) 'nothing is left of it'
}

'== the app''s own zip'
Update $AppZip
Check ($report.StartsWith('SELFTEST PASS')) 'the new version runs, with the built-in engine'
Check ($report -match 'update: (Installed|Updated|The other version)') 'and says that it is installed'
Check (Same "$app\MediaVault (previous).exe" "$Release\MediaVault.exe") 'the version before is kept'
Check ((Version "$app\README.txt") -ne 'an old readme') 'the files beside it are new'
Check ((Version "$app\build.txt") -match '^build \S+') 'with the build number'
Check (Test-Path "$app\WebView2\only in the old engine.txt") 'the engine was left alone'

'== web engine and video tool'
Update $partsZip
Check ($report -match 'SELFTEST PASS' -and $report -match 'update: Installed: ') 'installed, and the app runs on the new engine'
Check (-not (Test-Path "$app\WebView2\only in the old engine.txt")) 'nothing of the old engine is left'
Check ((Version "$app\tools\VERSION.txt") -ne 'an old tool') 'the video tool is the new one'

'== a file that another program has open'
Set-Content "$app\tools\VERSION.txt" 'in use'
$held = [IO.File]::Open("$app\tools\VERSION.txt", 'Open', 'Read', 'Read')
Set-Content "$app\WebView2\mark.txt" 'x'
Update $partsZip
$held.Close()
Check ($report -match 'not installed, and nothing was changed') 'it says that nothing was installed'
Check ((Test-Path "$app\WebView2\mark.txt") -and (Version "$app\tools\VERSION.txt") -eq 'in use') 'everything is as it was'
Check (Test-Path "$app\tools\ffmpeg.exe") 'with all its files'

'== a version that does not start'
Update "$root\broken.zip"
Check ($report -match "didn't start, so the one from before is back") 'the version before is back, and says so'
Check (Same "$app\MediaVault.exe" "$Release\MediaVault.exe") 'MediaVault.exe is the good one'

'== going back to the version before'
# The same program, but another file (a byte at the end changes nothing for Windows).
$f = [IO.File]::Open("$app\MediaVault (previous).exe", 'Append'); $f.WriteByte(1); $f.Close()
$before = (Get-FileHash "$app\MediaVault (previous).exe").Hash
Update 'previous'
Check ($report -match 'SELFTEST PASS' -and $report -match 'update: This is build|update: The version from before is back') 'the app runs, and says that it went back'
Check ((Get-FileHash "$app\MediaVault.exe").Hash -eq $before) 'MediaVault.exe is the version from before'
Check (Same "$app\MediaVault (previous).exe" "$Release\MediaVault.exe") 'and the two changed places'

'== diagnostics.log'
(Get-Content "$app\data\diagnostics.log" -ErrorAction Ignore) -match 'update: '
if ($bad) { "$bad checks failed"; exit 1 }
'All good.'
exit 0
