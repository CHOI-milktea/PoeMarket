@echo off
cd /d "%~dp0"
setlocal

rem Publishes the GitHub release for the version in Cargo.toml, attaching
rem dist\PoeMarket\PoeMarket.exe (run build.bat first, commit and push).
rem   release.bat              notes from release-notes.txt (UTF-8, not committed)
rem   release.bat notes.txt    notes from another file
rem The first 12 lines of the notes show in the in-app update prompt.
rem The work is done by release.ps1 (JSON and HTTPS are awkward in cmd).

set "NOTES=%~1"
if "%NOTES%"=="" set "NOTES=release-notes.txt"
if not exist "%NOTES%" (
    echo Write what changed in %NOTES% ^(UTF-8^) and run this again.
    pause
    exit /b 1
)

powershell -NoProfile -ExecutionPolicy Bypass -File "release.ps1" -Notes "%NOTES%"
set "RC=%ERRORLEVEL%"
pause
exit /b %RC%
