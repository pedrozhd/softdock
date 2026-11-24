# Compila o SoftDock com o Rust GNU + MinGW-w64 (WinLibs), sem o Visual Studio.
# Uso: .\build.ps1            -> cargo build --release --locked
#      .\build.ps1 test       -> cargo test (ou qualquer outro comando do cargo)
$ErrorActionPreference = 'Stop'
$mingw = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\BrechtSanders.WinLibs*\mingw64\bin" -Directory | Select-Object -First 1
if (-not $mingw) { throw 'MinGW-w64 não encontrado: winget install BrechtSanders.WinLibs.POSIX.UCRT' }
$env:Path = "$HOME\.cargo\bin;$($mingw.FullName);$env:Path"

# O colordb liga com a winsqlite3.dll do Windows; no MinGW a lib de importação é gerada aqui.
$libs = "$PSScriptRoot\target\gnu-libs"
if (-not (Test-Path "$libs\libwinsqlite3.a")) {
    New-Item -ItemType Directory -Force $libs | Out-Null
    Push-Location $libs
    gendef "$env:WINDIR\System32\winsqlite3.dll" | Out-Null
    dlltool -d winsqlite3.def -D winsqlite3.dll -l libwinsqlite3.a
    Pop-Location
}
$env:LIBRARY_PATH = $libs

Set-Location $PSScriptRoot
if ($args.Count -eq 0) { cargo build --release --locked } else { cargo @args }
exit $LASTEXITCODE
