@echo off
rem Copies the helper to where the plugin looks for it. Run again to update.
setlocal
set "DEST=%LOCALAPPDATA%\WallpaperIsland"
set "EXE=%~dp0wallpaper-island.exe"
if not exist "%EXE%" set "EXE=%~dp0helper\target\release\wallpaper-island.exe"
if not exist "%EXE%" (
  echo wallpaper-island.exe is missing. Download the release, or build it: see README.md
  exit /b 1
)
if not exist "%DEST%" mkdir "%DEST%"
copy /y "%EXE%" "%DEST%\wallpaper-island.exe" >nul || exit /b 1
echo Installed in %DEST%
