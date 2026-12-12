# Authenticode-sign one file. Called by the release workflow for Seek.exe and the
# installer, through Tauri's signCommand, when a certificate is set.
#
# The certificate and its password come from the environment, never from the
# command line, so they don't show up in a process list or a log:
#   SEEK_CODESIGN_PFX_FILE   path of the .pfx
#   SEEK_CODESIGN_PASSWORD   its password
#   SEEK_CODESIGN_TIMESTAMP  timestamp server (optional)
param([Parameter(Mandatory)][string]$File)
$ErrorActionPreference = 'Stop'

$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $signtool) { throw 'signtool.exe not found (Windows SDK)' }
if (-not $env:SEEK_CODESIGN_PFX_FILE -or -not (Test-Path $env:SEEK_CODESIGN_PFX_FILE)) { throw 'SEEK_CODESIGN_PFX_FILE is not set' }

# A timestamp keeps the signature valid after the certificate expires.
$timestamp = if ($env:SEEK_CODESIGN_TIMESTAMP) { $env:SEEK_CODESIGN_TIMESTAMP } else { 'http://timestamp.digicert.com' }
& $signtool.FullName sign /f $env:SEEK_CODESIGN_PFX_FILE /p $env:SEEK_CODESIGN_PASSWORD /fd sha256 /tr $timestamp /td sha256 $File
if ($LASTEXITCODE -ne 0) { throw "signtool failed ($LASTEXITCODE) for $File" }
