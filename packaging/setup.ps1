# setup.ps1 - vtrex per-user installer (Windows). Linux/macOS: setup.sh.
#
# Mirrors setup.sh: install the binary to %LOCALAPPDATA%\vtrex, then either
# download the MD subset (~787 MB, manifest-verified) from the T.REX ARMS
# download-all page, or save the full-collection .torrent to the Desktop
# for your own client. Then drive verify -> extract -> build-index through
# the daemon control API (POST /api/<action>; poll GET /api/status,
# action.phase done/failed terminal) and print connection hints.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File setup.ps1
#   .\setup.ps1 -CorpusDirect          skip the prompt, download the MD subset
#   .\setup.ps1 -CorpusTorrent         skip the prompt, save the torrent to Desktop
#   .\setup.ps1 -CorpusDir C:\path     index an existing corpus root (MD/ + index.csv)
#   .\setup.ps1 -BinFile C:\path\vtrex.exe
#   .\setup.ps1 -ForceDownload
#
# No admin rights required. Needs: Windows 10+ (tar.exe for extraction,
# BITS for resumable downloads - falls back to Invoke-WebRequest).
param(
    [string]$BinFile,
    [switch]$CorpusDirect,
    [switch]$CorpusTorrent,
    [string]$CorpusDir,
    [switch]$ForceDownload,
    [switch]$CorpusOnly,
    [string]$VaultVersion = "2026-11"
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Vault       = "https://files.trex-arms.com/vault/$VaultVersion"
$MdZipUrl    = "$Vault/FieldManualVault_MD_$VaultVersion.zip"
$MdZipName   = "FieldManualVault_MD_$VaultVersion.zip"
$TorrentUrl  = "$Vault/FieldManualVault_$VaultVersion.torrent"
$TorrentName = "FieldManualVault_$VaultVersion.torrent"
# SHA-256 of the torrent as published on the download-all page (2026-12-15).
$TorrentSha  = "e3bd94f1e1d2f0ba40007718fdb52a863379f8333f74a2007c7caaf381204bb9"
$ReleaseBase = "https://base.societus.club/societus/vtrex-local/releases/download/v0.1.0"

$InstallDir = Join-Path $env:LOCALAPPDATA "vtrex"
$Exe        = Join-Path $InstallDir "vtrex.exe"
$CorpusHome = Join-Path $env:USERPROFILE "trex-vault"
$DataDir    = Join-Path $env:USERPROFILE ".local\share\fmv"

# The daemon resolves its data dir from HOME; on Windows set it explicitly so
# `vtrex config set` (CLI) and `vtrex serve` (daemon) agree on config.toml.
if (-not $env:HOME) { $env:HOME = $env:USERPROFILE }

function Die($msg)  { Write-Host "setup.ps1: $msg" -ForegroundColor Red; exit 1 }
function Log($msg)  { Write-Host "setup.ps1: $msg" }

# --- binary -------------------------------------------------------------------
function Get-File([string]$url, [string]$dest) {
    # Rung 1: curl.exe (ships with Windows 10 1803+) - works in headless/SSH
    # sessions and resumes partial files with -C -. BITS below needs an
    # interactive user session and fails there with HRESULT 0x800704DD.
    if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
        & curl.exe -fSL --retry 3 --retry-delay 2 -C - -o $dest $url
        if ($LASTEXITCODE -eq 0 -and (Test-Path $dest) -and ((Get-Item $dest).Length -gt 0)) { return $true }
        Log "curl.exe failed (exit $LASTEXITCODE) - trying the next method"
        Remove-Item $dest -Force -ErrorAction SilentlyContinue
    }
    try {
        Import-Module BitsTransfer -ErrorAction SilentlyContinue
        if (Get-Command Start-BitsTransfer -ErrorAction SilentlyContinue) {
            Start-BitsTransfer -Source $url -Destination $dest
            if ((Test-Path $dest) -and ((Get-Item $dest).Length -gt 0)) { return $true }
        }
    } catch { Log "BITS unavailable: $($_.Exception.Message)" }
    try {
        Invoke-WebRequest -Uri $url -OutFile $dest -UseBasicParsing
        if ((Test-Path $dest) -and ((Get-Item $dest).Length -gt 0)) { return $true }
    } catch { Log "Invoke-WebRequest failed: $($_.Exception.Message)" }
    Remove-Item $dest -Force -ErrorAction SilentlyContinue
    return $false
}

if ($BinFile) {
    if (-not (Test-Path $BinFile)) { Die "--BinFile not found: $BinFile" }
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Copy-Item $BinFile $Exe -Force
} else {
    $url = if ($env:VTREX_BIN_URL) { $env:VTREX_BIN_URL } else { "$ReleaseBase/vtrex-x86_64-pc-windows-gnu.exe" }
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Log "downloading binary from $url"
    if (-not (Get-File $url $Exe)) {
        Die "binary download failed from $url - if the v0.1.0 release is not published yet, pass -BinFile or set VTREX_BIN_URL"
    }
    if ((Get-Item $Exe).Length -eq 0) { Remove-Item $Exe -Force; Die "downloaded binary is empty" }
}
Log "installed $Exe"

# Add to the user PATH if missing (no admin needed for the user scope).
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath -notlike "*$InstallDir*") {
    [Environment]::SetEnvironmentVariable("Path", "$userPath;$InstallDir", "User")
    $env:Path = "$env:Path;$InstallDir"
    Log "added $InstallDir to your user PATH (new shells pick it up automatically)"
}

# --- corpus mode ---------------------------------------------------------------
if ($CorpusDir)      { $mode = "dir" }
elseif ($CorpusDirect) { $mode = "direct" }
elseif ($CorpusTorrent) { $mode = "torrent" }
else {
    Write-Host ""
    Write-Host "How do you want the manuals?"
    Write-Host "  [1] Direct download - MD subset (~787 MB) from the T.REX download-all"
    Write-Host "      page; self-contained zip, manifest-verified, then per-file verified"
    Write-Host "      by vtrex (default)"
    Write-Host "  [2] Torrent file - save the full-collection .torrent (~108 GB) to your"
    Write-Host "      Desktop; your own client fetches whatever you select"
    $answer = Read-Host "Choose [1/2] (default 1)"
    $mode = if ($answer -eq "2") { "torrent" } else { "direct" }
}

function Get-Sha([string]$path) { (Get-FileHash -Path $path -Algorithm SHA256).Hash.ToLower() }

# --- option 2: torrent to Desktop ----------------------------------------------
if ($mode -eq "torrent") {
    $desk = [Environment]::GetFolderPath("Desktop")
    $dest = Join-Path $desk $TorrentName
    Log "downloading $TorrentUrl (~600 KB)"
    if (-not (Get-File $TorrentUrl $dest)) { Die "torrent download failed" }
    $got = Get-Sha $dest
    if ($got -ne $TorrentSha) {
        Remove-Item $dest -Force
        Die "torrent sha256 mismatch (got $got) - deleted; retry or fetch from the download-all page"
    }
    Log "saved $dest (sha256 verified)"
    Write-Host ""
    Write-Host @"

Next steps (in your torrent client - qBittorrent, Transmission 4, Deluge 2, BiglyBT):
  1. Open the .torrent file just saved to your Desktop.
  2. DESELECT PDF/ and EPUB/ - keep MD/, citation-map/, index.csv,
     SHA256SUMS (README.md optional). That subset is ~1-3 GB of the ~108 GB.
  3. After the download finishes, index it with vtrex:
       .\setup.ps1 -CorpusDir C:\path\to\the\folder
  (Prefer the Kiwix ZIM instead? It is a separate torrent on the same page.)

vtrex itself is installed and ready - indexing happens once the corpus lands.
"@
    exit 0
}

# --- option 1 / explicit dir -----------------------------------------------------
if ($mode -eq "dir") {
    if (-not (Test-Path (Join-Path $CorpusDir "MD")))      { Die "-CorpusDir must contain an MD subdirectory: $CorpusDir" }
    if (-not (Test-Path (Join-Path $CorpusDir "index.csv"))) { Die "-CorpusDir must contain index.csv: $CorpusDir" }
    $corpusRoot = $CorpusDir
} else {
    $corpusRoot = Join-Path $CorpusHome "FieldManualVault"
    if ((Test-Path (Join-Path $corpusRoot "MD")) -and (Test-Path (Join-Path $corpusRoot "index.csv")) -and -not $ForceDownload) {
        Log "corpus already present at $corpusRoot (-ForceDownload to redo)"
    } else {
        $dlDir = Join-Path $CorpusHome "download"
        New-Item -ItemType Directory -Force -Path $dlDir | Out-Null
        $zip = Join-Path $dlDir $MdZipName
        $zipOk = (Test-Path $zip) -and ((Get-Item $zip).Length -gt 0)
        if (-not $zipOk -or $ForceDownload) {
            Log "downloading $MdZipUrl (~787 MB)"
            if (-not (Get-File $MdZipUrl $zip)) { Die "MD zip download failed - re-run to retry (partial files are cleaned up on failure)" }
        } else { Log "zip already downloaded: $zip" }
        Log "extracting into $CorpusHome ..."
        # tar.exe (bsdtar, ships with Windows 10+) handles the 787 MB zip far
        # faster than Expand-Archive; fall back when it is missing.
        if (Get-Command tar -ErrorAction SilentlyContinue) {
            tar -xf $zip -C $CorpusHome
            if ($LASTEXITCODE -ne 0) { Die "extraction failed (tar rc=$LASTEXITCODE) - delete $zip and re-run" }
        } else {
            Expand-Archive -Path $zip -DestinationPath $CorpusHome -Force
        }
        if (-not (Test-Path (Join-Path $corpusRoot "MD"))) { Die "expected $corpusRoot\MD after extraction" }
        # Manifest pre-check: verify every present file (the manifest covers
        # the whole torrent; PDF/EPUB entries are absent and skipped).
        $man = Join-Path $corpusRoot "SHA256SUMS"
        if (Test-Path $man) {
            Log "manifest pre-check ..."
            $checked = 0; $failed = 0
            Get-Content $man | ForEach-Object {
                $line = $_
                if (-not $line) { return }
                $parts = $line.Split(' ', 2)
                if ($parts.Count -lt 2) { return }
                $h = $parts[0]
                $p = $parts[1].TrimStart('*', ' ')
                $full = Join-Path $corpusRoot $p
                if (Test-Path $full) {
                    $checked++
                    if ((Get-Sha $full) -ne $h) { $failed++ }
                }
            }
            if ($failed -gt 0) { Die "$failed of $checked manifest files FAILED - the zip is corrupt; delete $zip and re-run" }
            Log "manifest OK: $checked files verified"
        }
    }
}

if ($CorpusOnly) {
    Log "corpus ready at $corpusRoot (-CorpusOnly: stopping before config/daemon/index)"
    Log "index it later with:  .\setup.ps1 -CorpusDir $corpusRoot"
    exit 0
}

# --- config + daemon + actions ----------------------------------------------------
& $Exe config set corpus_path $corpusRoot
if ($LASTEXITCODE -ne 0) { Die "vtrex config set corpus_path failed - run it manually" }
Log "corpus_path set to $corpusRoot"

$cfg = Join-Path $DataDir "config.toml"
$port = 8420
if (Test-Path $cfg) {
    $mcpBlock = $false
    foreach ($line in Get-Content $cfg) {
        if ($line -match '^\s*\[') { $mcpBlock = ($line -match 'mcp'); continue }
        if ($mcpBlock -and $line -match '^\s*port\s*=*\s*(\d+)') { $port = [int]$Matches[1]; break }
    }
}
$base = "http://127.0.0.1:$port"

New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
$daemonUp = $false
try { Invoke-RestMethod -Uri "$base/healthz" -TimeoutSec 4 | Out-Null; $daemonUp = $true } catch {}
if ($daemonUp) {
    Log "daemon already running at $base"
} else {
    Log "starting daemon (log: $DataDir\serve.log) ..."
    Start-Process -FilePath $Exe -ArgumentList "serve" -WindowStyle Hidden `
        -RedirectStandardOutput (Join-Path $DataDir "serve.log") `
        -RedirectStandardError  (Join-Path $DataDir "serve.err.log")
    $up = $false
    for ($i = 0; $i -lt 30; $i++) {
        Start-Sleep -Seconds 1
        try { Invoke-RestMethod -Uri "$base/healthz" -TimeoutSec 3 | Out-Null; $up = $true; break } catch {}
    }
    if (-not $up) { Die "daemon did not start - check $DataDir\serve.log" }
    Log "daemon up at $base"
}

function Wait-Action([string]$name, [int]$timeoutSec) {
    try {
        Invoke-RestMethod -Method Post -Uri "$base/api/$name" -TimeoutSec 15 | Out-Null
    } catch {
        $resp = $_.Exception.Response
        if ($resp -and [int]$resp.StatusCode -eq 409) {
            Die "another vtrex action is already running - let it finish (vtrex tui, or GET $base/api/status) and re-run"
        }
        Die "POST /api/$name failed: $($_.Exception.Message)"
    }
    Start-Sleep -Seconds 2   # let run_action set its first phase; avoid racing a stale "done"
    $elapsed = 0; $last = ""
    while ($elapsed -lt $timeoutSec) {
        Start-Sleep -Seconds 3; $elapsed += 3
        try { $s = Invoke-RestMethod -Uri "$base/api/status" -TimeoutSec 8 } catch { continue }
        $phase = if ($s.action) { $s.action.phase } else { "unknown" }
        if ($phase -ne $last) {
            $detail = ""
            if ($s.action) {
                $detail = "$($s.action.message)"
                if ($null -ne $s.action.done -and $null -ne $s.action.total) { $detail = "($($s.action.done)/$($s.action.total)) $detail" }
            }
            Log "  [$name] $phase $detail"
            $last = $phase
        }
        if ($phase -eq "done")   { return }
        if ($phase -eq "failed") { Die "action '$name' failed: $detail - see $DataDir\serve.log" }
    }
    Die "action '$name' timed out after $timeoutSec s"
}

Log "running verify (sha256 vs index.csv; ~30 s for 6,472 pubs) ..."
Wait-Action "verify" 900
Log "running extract (family zips -> md\; ~15 s) ..."
Wait-Action "extract" 1800
Log "running build-index (SQLite FTS5; ~2 min) ..."
Wait-Action "build-index" 3600

$ready = "unknown"
try { $st = Invoke-RestMethod -Uri "$base/api/status" -TimeoutSec 8; if ($null -ne $st.ready) { $ready = $st.ready } } catch {}

Write-Host @"

==============================================================
vtrex is ready (status: $ready).

  Corpus:   $corpusRoot
  Daemon:   $base  (log: $DataDir\serve.log)
  Docs:     $base/docs
  TUI:      vtrex tui
  MCP:      $base/mcp
  Hermes:   hermes config set mcp_servers.fmv_local.url $base/mcp
  Clients:  GET $base/api/connect  (per-client snippets)
  Stop:     Get-Process vtrex | Stop-Process
==============================================================
"@