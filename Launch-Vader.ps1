param(
    [string]$GameDir,
    [string]$BuildDir,
    [switch]$Preload
)
$ErrorActionPreference = "Stop"

# The build's own folder: where this script and victory.exe live.
if (-not $BuildDir) { $BuildDir = Split-Path -Parent $MyInvocation.MyCommand.Path }
$exe = Join-Path $BuildDir "victory.exe"
if (-not (Test-Path $exe)) { throw "victory.exe was not found in $BuildDir" }

if (-not $GameDir) { throw "Pass -GameDir <your game folder with game_scarlett_master.exe>" }
$game = Join-Path $GameDir "game_scarlett_master.exe"
if (-not (Test-Path $game)) { throw "No game_scarlett_master.exe in $GameDir" }

$args = @("play", $game, "--series-s")
if ($Preload) { $args += "--preload" }
& $exe @args
exit $LASTEXITCODE
