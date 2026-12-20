@echo off
setlocal EnableExtensions
title rsaber: copy imported DLC songs to the Steam Frame
call "%~dp0_common.cmd"

if not exist "%DATA%\dlc\*.zip" (
    echo No imported DLC songs found. Run 2-import-dlc-songs.cmd first.
    goto end
)
where ssh >nul 2>nul
if errorlevel 1 (
    echo The OpenSSH client is missing. Windows settings: System - Optional features - add "OpenSSH Client".
    goto end
)

set "HOST=%~1"
if not defined HOST set "HOST=frame"
echo Copying the DLC songs to the Frame (%HOST%). Password: Developer settings of the Frame (user steamos).
pushd "%DATA%"
tar -cf - dlc | ssh -o StrictHostKeyChecking=accept-new -o ConnectTimeout=15 steamos@%HOST% "mkdir -p ~/Applications/rsaber/maps && tar -xf - -C ~/Applications/rsaber/maps --strip-components=1 && echo Songs on the Frame: $(ls ~/Applications/rsaber/maps | wc -l)"
popd

:end
echo.
pause
