# Installs the newest release build over the installed Meme Store.
#
#   1. closes the app if it is running
#   2. copies library.db (+ -wal/-shm) to backups-before-update\<time>\ (last 10 kept)
#   3. runs the NSIS installer from target\release\bundle\nsis silently (upgrades in place)
#   4. starts the app again
#
# Run it with update.cmd (double-click, or `explorer.exe update.cmd` from a sandboxed shell
# so %APPDATA% is the real one). A log goes to %APPDATA%\com.memestore.desktop\update.log.

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$data = Join-Path $env:APPDATA "com.memestore.desktop"
$lib = Join-Path $data "library"
New-Item -ItemType Directory -Force $data | Out-Null
$log = Join-Path $data "update.log"

function Write-Log($msg) {
  $line = "{0}  {1}" -f (Get-Date -Format "yyyy-MM-dd HH:mm:ss"), $msg
  Write-Host $line
  Add-Content -Path $log -Value $line -Encoding utf8
}

try {
  Write-Log "---- update started (repo: $repo)"

  $installer = Get-ChildItem (Join-Path $repo "target\release\bundle\nsis") -Filter "*-setup.exe" -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
  if (-not $installer) { throw "No installer found. Build one first: npm run tauri build" }
  Write-Log "installer: $($installer.Name) ($([math]::Round($installer.Length / 1MB, 1)) MB, built $($installer.LastWriteTime))"

  # 1. Close the app (ask nicely first, so SQLite finishes its writes).
  $procs = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -in @("Meme Store", "meme-store") }
  if ($procs) {
    Write-Log "closing the running app"
    $exe = ($procs | Select-Object -First 1).Path
    $procs | ForEach-Object { [void]$_.CloseMainWindow() }
    $procs | Wait-Process -Timeout 5 -ErrorAction SilentlyContinue
    $procs = $procs | Where-Object { -not $_.HasExited }
    if ($procs -and $exe) {
      # Since 0.1.12 closing the window only hides it to the tray; "--quit" asks it to exit.
      Write-Log "asking the app in the tray to quit"
      Start-Process -FilePath $exe -ArgumentList "--quit"
      $procs | Wait-Process -Timeout 15 -ErrorAction SilentlyContinue
      $procs = $procs | Where-Object { -not $_.HasExited }
    }
    if ($procs) {
      Write-Log "app didn't close in 15 s, stopping it"
      $procs | Stop-Process -Force
      Start-Sleep -Seconds 1
    }
  }

  # 2. Safety copy of the database (the app also backs up by itself before any schema change).
  $db = Join-Path $lib "library.db"
  if (Test-Path $db) {
    $dest = Join-Path $data ("backups-before-update\" + (Get-Date -Format "yyyyMMdd-HHmmss"))
    New-Item -ItemType Directory -Force $dest | Out-Null
    foreach ($f in @("library.db", "library.db-wal", "library.db-shm")) {
      $p = Join-Path $lib $f
      if (Test-Path $p) { Copy-Item $p $dest }
    }
    Write-Log "database copied to $dest"
    Get-ChildItem (Join-Path $data "backups-before-update") -Directory | Sort-Object Name -Descending |
      Select-Object -Skip 10 | Remove-Item -Recurse -Force
  } else {
    Write-Log "no library yet at $db (fresh install)"
  }

  # 3. Install silently.
  Write-Log "installing"
  $p = Start-Process -FilePath $installer.FullName -ArgumentList "/S" -Wait -PassThru
  if ($p.ExitCode -ne 0) { throw "installer exited with code $($p.ExitCode)" }

  # 4. Find the installed exe and start it.
  $exe = $null
  foreach ($root in @("HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall", "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall")) {
    $key = Get-ChildItem $root -ErrorAction SilentlyContinue |
      Where-Object { (Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue).DisplayName -eq "Meme Store" } | Select-Object -First 1
    if ($key) {
      $icon = (Get-ItemProperty $key.PSPath).DisplayIcon
      if ($icon) { $exe = $icon.Trim('"') -replace ',\d+$', '' }
      $ver = (Get-ItemProperty $key.PSPath).DisplayVersion
      break
    }
  }
  if (-not $exe -or -not (Test-Path $exe)) {
    $exe = Get-ChildItem (Join-Path $env:LOCALAPPDATA "Meme Store") -Filter "*.exe" -ErrorAction SilentlyContinue |
      Where-Object { $_.Name -notlike "uninstall*" } | Select-Object -First 1 -ExpandProperty FullName
  }
  if (-not $exe) { throw "installed, but couldn't find the app's exe" }
  Write-Log "installed version $ver at $exe"
  Start-Process -FilePath $exe
  Write-Log "app started. done."
} catch {
  Write-Log "FAILED: $_"
  exit 1
}
