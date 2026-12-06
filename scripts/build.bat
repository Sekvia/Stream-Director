@echo off
title Stream Director - build installer
cd /d "%~dp0\.."
echo.
echo  Getting the latest version from GitHub...
git pull --ff-only
if errorlevel 1 echo  (Could not update from GitHub - building the version already here.)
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
