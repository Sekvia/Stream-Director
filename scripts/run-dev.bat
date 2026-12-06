@echo off
title Stream Director - development run
cd /d "%~dp0\.."
echo.
echo  Starting Stream Director in development mode (with a console window for debugging)...
echo.
"%USERPROFILE%\.cargo\bin\cargo.exe" tauri dev
pause
