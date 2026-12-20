@echo off
setlocal EnableExtensions
title rsaber: import purchased Beat Saber songs (DLC)
call "%~dp0_common.cmd"

rem Converts the music packs you bought for Beat Saber into rsaber maps (personal use only).
rem Result: frame-data\dlc\*.zip, then 4-copy-dlc-songs-to-frame.cmd.

set "BS=%~1"
if not defined BS set "BS=%BS_DEFAULT%"
if not exist "%BS%\Beat Saber_Data" (
    echo Beat Saber was not found in: %BS%
    set /p "BS=Path to your Beat Saber folder (the one with Beat Saber.exe): "
)
if not defined PY (
    echo Python 3 was not found. Install it from python.org.
    goto end
)

if not exist "%DATA%\dlc" mkdir "%DATA%\dlc"
echo Importing purchased songs to %DATA%\dlc ... (already imported songs are skipped)
%PY% "%REPO%\tools\bs_env_import\bs_dlc_import.py" "%BS%" "%DATA%\dlc"

:end
echo.
pause
