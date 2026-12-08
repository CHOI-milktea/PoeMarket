@echo off
cd /d "%~dp0"
setlocal

rem Build output outside OneDrive (sync load, file locks).
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\poe_market_rs\target"

rem Builds dist\PoeMarket\PoeMarket.exe (the Rust version) - a single exe,
rem no _internal folder. Settings and price caches live next to it.
rem Messages are in English on purpose: cmd shows Korean as mojibake under
rem some code pages.

rem ---- Toolchain ------------------------------------------------------------
set "CARGO=cargo"
where cargo >nul 2>&1
if errorlevel 1 set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" if not "%CARGO%"=="cargo" (
    echo cargo not found. Install Rust from https://rustup.rs first.
    pause
    exit /b 1
)

rem ---- Backup ---------------------------------------------------------------
rem No git history here, so zip the source and the previous build into
rem backup\<timestamp>\ before every build. Price caches and logs are left out
rem (large, and they re-download). Only the newest KEEP_BACKUPS are kept.
set "KEEP_BACKUPS=10"
set "STAMP="
for /f %%T in ('powershell -NoProfile -Command "Get-Date -Format yyyyMMdd-HHmmss"') do set "STAMP=%%T"
if not defined STAMP (
    echo Could not read the clock for the backup name. Nothing was built.
    pause
    exit /b 1
)
set "BK=backup\%STAMP%"
if not exist "%BK%" mkdir "%BK%"
echo Backing up to %BK% ...
rem full path: Git's tar on PATH cannot write zip files
"%SystemRoot%\System32\tar.exe" -a -cf "%BK%\source.zip" --exclude "./backup" --exclude "./dist" --exclude "./target" --exclude "*_cache.json" --exclude "*.log" .
if errorlevel 1 (
    echo Source backup failed. Nothing was built.
    pause
    exit /b 1
)
if exist "dist\PoeMarket\PoeMarket.exe" (
    "%SystemRoot%\System32\tar.exe" -a -cf "%BK%\previous_build.zip" --exclude "*_cache.json" --exclude "*.log" --exclude "PoeMarket/icons" -C "dist" "PoeMarket"
    if errorlevel 1 (
        echo Backup of the previous build failed. Nothing was built.
        pause
        exit /b 1
    )
)
powershell -NoProfile -Command "Get-ChildItem -LiteralPath 'backup' -Directory | Sort-Object Name -Descending | Select-Object -Skip %KEEP_BACKUPS% | Remove-Item -Recurse -Force"
echo.

rem ---- Tests ----------------------------------------------------------------
rem Parser, price and query tests. A failing test stops the build.
rem Built with the fast profile (incremental, no LTO): same tests, far less
rem compile time than a second full release build just for the tests.
echo Running tests...
"%CARGO%" test --profile fast --quiet
if errorlevel 1 (
    echo Tests failed. Nothing was built.
    pause
    exit /b 1
)
echo.

rem ---- Build ----------------------------------------------------------------
rem --features admin embeds a manifest requesting elevation (UAC prompt on
rem launch). The game runs elevated, and a normal process cannot send it keys
rem or see its mouse buttons (UIPI), so the release build must be elevated too.
rem Build output goes to %LOCALAPPDATA%\poe_market_rs\target (CARGO_TARGET_DIR above),
rem outside OneDrive.
echo Building...
"%CARGO%" build --release --features admin
if errorlevel 1 (
    echo Build failed. If it says "Access is denied", PoeMarket.exe from the
    echo target folder is still running - quit it from the tray icon and retry.
    pause
    exit /b 1
)
set "OUT=%LOCALAPPDATA%\poe_market_rs\target\release\PoeMarket.exe"

if not exist "dist\PoeMarket" mkdir "dist\PoeMarket"
copy /y "%OUT%" "dist\PoeMarket\PoeMarket.exe" >nul
if errorlevel 1 (
    echo.
    echo Could not replace dist\PoeMarket\PoeMarket.exe - it is probably running.
    echo Quit it from the tray icon and run build.bat again.
    pause
    exit /b 1
)

rem First build: seed settings and price caches from the Python version's
rem folder - same file names and formats - so it starts warm instead of
rem re-downloading. Files that already exist here are never overwritten.
set "PYDIST=..\poe_maket\dist\PoeMarket"
if exist "%PYDIST%" (
    if not exist "dist\PoeMarket\config.json" if exist "%PYDIST%\config.json" copy /y "%PYDIST%\config.json" "dist\PoeMarket" >nul
    for %%F in ("%PYDIST%\*_cache.json") do (
        if not exist "dist\PoeMarket\%%~nxF" copy /y "%%F" "dist\PoeMarket" >nul
    )
)

rem ---- Sign -----------------------------------------------------------------
rem Same certificate as the Python version (thumbprint in its sign_thumbprint.txt).
rem update.ps1 installs only releases signed by that certificate.
echo.
if exist "..\poe_maket\sign.ps1" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "..\poe_maket\sign.ps1" -Exe "dist\PoeMarket\PoeMarket.exe" -ThumbFile "..\poe_maket\sign_thumbprint.txt" -Out "dist\PoeMarket\trusted.txt"
    if errorlevel 1 (
        echo Signing failed.
        pause
        exit /b 1
    )
) else (
    echo ..\poe_maket\sign.ps1 not found - skipping signing.
)

rem Stamp the version from Cargo.toml so an updater can compare releases.
powershell -NoProfile -Command "(Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*\"(.+)\"' | Select-Object -First 1).Matches[0].Groups[1].Value" > "dist\PoeMarket\version.txt"

echo.
for %%A in ("dist\PoeMarket\PoeMarket.exe") do echo Done: dist\PoeMarket\PoeMarket.exe (%%~zA bytes)
echo It requests administrator rights on its own (UAC prompt on launch),
echo so it can reach the game when the game itself runs elevated.
pause
