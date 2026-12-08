@echo off
cd /d "%~dp0"
setlocal

rem Build output outside OneDrive (sync load, file locks).
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\poe_market_rs\target"

rem Quick try-out: builds with the "fast" profile (no LTO, incremental - a few
rem seconds after a small change instead of ~1.5 minutes), copies the exe into
rem dist\PoeMarket next to the settings and caches, and starts it.
rem No tests, no backup, no signing - use build.bat for a real release.
rem Messages are in English on purpose: cmd shows Korean as mojibake under
rem some code pages.

set "CARGO=cargo"
where cargo >nul 2>&1
if errorlevel 1 set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" if not "%CARGO%"=="cargo" (
    echo cargo not found. Install Rust from https://rustup.rs first.
    pause
    exit /b 1
)

echo Building (fast profile)...
"%CARGO%" build --profile fast --features admin
if errorlevel 1 (
    echo Build failed.
    pause
    exit /b 1
)

if not exist "dist\PoeMarket" mkdir "dist\PoeMarket"
copy /y "%LOCALAPPDATA%\poe_market_rs\target\fast\PoeMarket.exe" "dist\PoeMarket\PoeMarket.exe" >nul
if errorlevel 1 (
    echo.
    echo Could not replace dist\PoeMarket\PoeMarket.exe - it is probably running.
    echo Quit it from the tray icon and run run.bat again.
    pause
    exit /b 1
)

rem The exe asks for administrator rights itself (UAC prompt); start goes
rem through the shell, so the prompt appears. This window does not elevate.
echo Starting dist\PoeMarket\PoeMarket.exe ...
start "" "dist\PoeMarket\PoeMarket.exe"
