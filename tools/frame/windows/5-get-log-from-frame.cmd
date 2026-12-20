@echo off
setlocal EnableExtensions
title rsaber: get the log from the Steam Frame
call "%~dp0_common.cmd"

if not exist "%DATA%\logs" mkdir "%DATA%\logs"
set "HOST=%~1"
if not defined HOST set "HOST=frame"
ssh -o StrictHostKeyChecking=accept-new -o ConnectTimeout=15 steamos@%HOST% "cat ~/Applications/rsaber/rsaber.log" > "%DATA%\logs\rsaber.log"
if errorlevel 1 (
    echo Failed. Is the Frame on, in the same network, and Developer Mode with SSH enabled?
) else (
    echo The log is in %DATA%\logs\rsaber.log
)
echo.
pause
