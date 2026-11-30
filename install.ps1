# autocom installer for Windows (x86_64).
#   irm https://raw.githubusercontent.com/itwasme-ulrich/autocom/main/install.ps1 | iex
# Options (environment): $env:AUTOCOM_VERSION = "v0.1.0"; $env:AUTOCOM_DIR = "C:\tools\autocom"
# Running it again updates autocom.
# Uninstall:
#   .\install.ps1 -Uninstall            remove autocom, keep your settings and profiles
#   .\install.ps1 -Uninstall -Purge     also remove settings, profiles and remembered state
#   $env:AUTOCOM_UNINSTALL = "1"; irm .../install.ps1 | iex      (add $env:AUTOCOM_PURGE = "1" to purge)
$ErrorActionPreference = "Stop"
$Repo = if ($env:AUTOCOM_REPO) { $env:AUTOCOM_REPO } else { "itwasme-ulrich/autocom" }
$Dir = if ($env:AUTOCOM_DIR) { $env:AUTOCOM_DIR } else { Join-Path $env:LOCALAPPDATA "Programs\autocom" }
$Version = if ($env:AUTOCOM_VERSION) { $env:AUTOCOM_VERSION } else { "latest" }
$Uninstall = ($args -contains "-Uninstall") -or ($env:AUTOCOM_UNINSTALL -eq "1")
$Purge = ($args -contains "-Purge") -or ($env:AUTOCOM_PURGE -eq "1")

if ($Uninstall) {
    $Exe = Join-Path $Dir "autocom.exe"
    if (Test-Path $Exe) {
        # End background sessions first, so no autocom keeps a port open.
        try {
            foreach ($line in (& $Exe --sessions 2>$null)) {
                $name = ($line -split '\s+')[0]
                if ($name -and $name -ne "no") { & $Exe --kill $name 2>$null | Out-Null; Write-Host "autocom-install: ended background session $name" }
            }
        } catch {}
        Remove-Item -Force $Exe
        Write-Host "autocom-install: removed $Exe"
        if (-not (Get-ChildItem $Dir -Force -ErrorAction SilentlyContinue)) { Remove-Item -Force $Dir -ErrorAction SilentlyContinue }
    } else {
        Write-Host "autocom-install: autocom is not installed in $Dir"
    }
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $Parts = $UserPath -split ';' | Where-Object { $_ -and ($_ -ine $Dir) }
    if (($Parts -join ';') -ne $UserPath) {
        [Environment]::SetEnvironmentVariable("Path", ($Parts -join ';'), "User")
        Write-Host "autocom-install: removed $Dir from your PATH"
    }
    $Cfg = Join-Path $env:APPDATA "autocom"
    $State = Join-Path $env:LOCALAPPDATA "autocom"
    if ($Purge) {
        Remove-Item -Recurse -Force $Cfg, $State -ErrorAction SilentlyContinue
        Write-Host "autocom-install: removed settings and profiles ($Cfg) and state ($State)"
    } elseif (Test-Path $Cfg) {
        Write-Host "autocom-install: kept your settings and profiles in $Cfg (add -Purge to remove them too)"
    }
    Write-Host "autocom-install: done"
    return
}

# Inside the source folder: build it (needs Rust from https://rustup.rs and the MSVC build tools).
if ((Test-Path "Cargo.toml") -and (Select-String -Path "Cargo.toml" -Pattern '^name = "autocom"' -Quiet)) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "Rust is not installed: get it from https://rustup.rs, then run this again" }
    Write-Host "autocom-install: building from source"
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "build failed" }
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    Copy-Item "target\release\autocom.exe" (Join-Path $Dir "autocom.exe") -Force
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not ($UserPath -split ';' | Where-Object { $_ -ieq $Dir })) {
        [Environment]::SetEnvironmentVariable("Path", "$UserPath;$Dir", "User")
        $env:Path = "$env:Path;$Dir"
    }
    Write-Host "autocom-install: installed $(Join-Path $Dir 'autocom.exe')"
    return
}
if ($Repo -like "OWNER/*") { throw "no download location set yet: run this inside the source folder, or set `$env:AUTOCOM_REPO = '<github-user>/autocom'" }

$Target = "x86_64-pc-windows-msvc"
$Asset = "autocom-$Target.zip"
$Base = if ($Version -eq "latest") { "https://github.com/$Repo/releases/latest/download" } else { "https://github.com/$Repo/releases/download/$Version" }

[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$Tmp = Join-Path ([IO.Path]::GetTempPath()) ("autocom-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $Tmp | Out-Null
try {
    Write-Host "autocom-install: downloading $Asset ($Version)"
    Invoke-WebRequest -UseBasicParsing "$Base/$Asset" -OutFile "$Tmp\$Asset"
    try {
        Invoke-WebRequest -UseBasicParsing "$Base/$Asset.sha256" -OutFile "$Tmp\$Asset.sha256"
        $want = ((Get-Content "$Tmp\$Asset.sha256" -Raw).Trim() -split '\s+')[0].ToLower()
        $got = (Get-FileHash "$Tmp\$Asset" -Algorithm SHA256).Hash.ToLower()
        if ($want -ne $got) { throw "checksum mismatch (want $want, got $got)" }
        Write-Host "autocom-install: checksum ok"
    } catch [System.Net.WebException] {
        Write-Host "autocom-install: warning: no checksum file, skipping verification"
    }
    Expand-Archive -Path "$Tmp\$Asset" -DestinationPath $Tmp -Force
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    Copy-Item "$Tmp\autocom.exe" (Join-Path $Dir "autocom.exe") -Force
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not ($UserPath -split ';' | Where-Object { $_ -ieq $Dir })) {
    [Environment]::SetEnvironmentVariable("Path", "$UserPath;$Dir", "User")
    $env:Path = "$env:Path;$Dir"
    Write-Host "autocom-install: added $Dir to your PATH (new terminals pick it up)"
}
Write-Host "autocom-install: installed $(Join-Path $Dir 'autocom.exe')"
Write-Host "autocom-install: done. Try: autocom -L   then   autocom COM5"
