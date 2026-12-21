# Builds SizeCraft and packs the portable version into dist\SizeCraft-<version>-portable-win64.zip
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
cargo build --release --workspace
if ($LASTEXITCODE) { throw 'cargo build failed' }

$version = (Select-String -Path crates\gui\Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$name = "SizeCraft-$version-portable-win64"
$dir = "dist\$name"
Remove-Item -Recurse -Force $dir, "dist\$name.zip" -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dir | Out-Null

Copy-Item target\release\sizecraft-gui.exe "$dir\SizeCraft.exe"
Copy-Item target\release\sizecraft.exe "$dir\sizecraft-cli.exe"
Copy-Item LICENSE "$dir\LICENSE.txt"
@"
SizeCraft $version - portable version

Nothing to install: run SizeCraft.exe. It works from any folder or a USB stick.

Because this portable.txt file is here, SizeCraft keeps its settings, locks and
history in the SizeCraft-data folder next to it, not on the computer.
Delete this file to keep them in %LOCALAPPDATA%\SizeCraft instead, like a normal install.
To remove SizeCraft, delete this folder.

sizecraft-cli.exe is the command line version. Run "sizecraft-cli --help" for its commands.

https://github.com/CroatianApoxyomenos/SizeCraft
"@ | Set-Content -Encoding utf8 "$dir\portable.txt"

Compress-Archive -Path $dir -DestinationPath "dist\$name.zip"
Get-Item "dist\$name.zip" | Select-Object Name, @{n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
