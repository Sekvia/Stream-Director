@echo off
title Stream Director - build installer
cd /d "%~dp0\.."
echo.
echo  Building Stream Director (the first build takes 5-15 minutes, later ones are faster)...
echo.
"%USERPROFILE%\.cargo\bin\cargo.exe" tauri build
if errorlevel 1 (
  echo.
  echo  BUILD FAILED. Copy the red error text above and send it to Claude.
  pause
  exit /b 1
)
echo.
echo  Done! The installer is in target\release\bundle\nsis
explorer "target\release\bundle\nsis"
pause
