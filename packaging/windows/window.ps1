# Builds the window of the setup. Without an engine, inband-window.exe, the window of an installed
# InBand. With one, InBand-Setup.exe, which has the engine inside. It runs without the secrets of the
# signature.
#
# usage: packaging/windows/window.ps1 <output file> [<InBand-Engine.exe>] [-Features preview]
param([Parameter(Mandatory)][string]$Output, [string]$Engine, [string]$Features)
$ErrorActionPreference = 'Stop'

if ($env:WINDOWS_CERTIFICATE) { throw 'this step must not have the certificate' }
$setup = Join-Path $PSScriptRoot '..\..\setup'
if ($Engine) { $env:INBAND_ENGINE = (Resolve-Path $Engine).Path } else { Remove-Item Env:INBAND_ENGINE -ErrorAction SilentlyContinue }
# The C runtime is in the program, as in inband.exe.
$env:RUSTFLAGS = '-C target-feature=+crt-static'
$arguments = @('build', '--release', '--locked', '--manifest-path', (Join-Path $setup 'Cargo.toml'))
if ($Features) { $arguments += '--features', $Features }
cargo @arguments
if ($LASTEXITCODE -ne 0) { throw "cargo failed: $LASTEXITCODE" }
Copy-Item (Join-Path $setup 'target\release\inband-setup.exe') $Output
"$Output`: $((Get-Item $Output).Length) bytes"
