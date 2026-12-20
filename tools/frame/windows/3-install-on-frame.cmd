@echo off
setlocal EnableExtensions
title rsaber: install on the Steam Frame
call "%~dp0_common.cmd"

rem Downloads the latest Steam Frame build and copies it, together with frame-data\maps and
rem frame-data\environments, via SSH to the headset (Developer Mode, user steamos).
rem Optional first argument: host name or IP address of the Frame (default: frame, frame.local).

if not exist "%DATA%" mkdir "%DATA%"
if not exist "%DATA%\maps" mkdir "%DATA%\maps"

echo Downloading the latest rsaber build ...
curl.exe -fL --retry 2 --connect-timeout 15 -o "%DATA%\rsaber_pcvr_linux_arm64.new" "https://github.com/PodeCaradox/rsaber/releases/download/frame-latest/rsaber_pcvr_linux_arm64"
if errorlevel 1 (
    echo Download failed, the existing build is used.
    if exist "%DATA%\rsaber_pcvr_linux_arm64.new" del "%DATA%\rsaber_pcvr_linux_arm64.new"
) else (
    move /y "%DATA%\rsaber_pcvr_linux_arm64.new" "%DATA%\rsaber_pcvr_linux_arm64" >nul
)
if not exist "%DATA%\rsaber_pcvr_linux_arm64" (
    echo No rsaber build found.
    goto end
)
copy /y "%REPO%\tools\frame\install-on-frame.sh" "%DATA%\install-on-frame.sh" >nul

where ssh >nul 2>nul
if errorlevel 1 (
    echo The OpenSSH client is missing. Windows settings: System - Optional features - add "OpenSSH Client".
    goto end
)

echo.
echo Copying rsaber to the Steam Frame. You will be asked for the password you set in the
echo Developer settings of the Frame (user steamos).
echo.
if not "%~1"=="" (
    call :install %1
) else (
    call :install frame
    if errorlevel 255 (
        echo Trying frame.local ...
        call :install frame.local
    )
)
if errorlevel 1 (
    echo.
    echo Installation failed. Is the Frame on, in the same network, and Developer Mode with SSH enabled?
) else (
    echo.
    echo Done! Start rsaber from the Steam library on the Frame.
)
goto end

:install
pushd "%REPO%"
tar -cf - --exclude=dlc --exclude=sabers frame-data | ssh -o StrictHostKeyChecking=accept-new -o ConnectTimeout=15 steamos@%1 "set -e; U=$HOME/Applications/rsaber.upload; rm -rf $U; mkdir -p $U; tar -xf - -C $U; bash $U/frame-data/install-on-frame.sh; rm -rf $U"
set "RC=%errorlevel%"
popd
exit /b %RC%

:end
echo.
pause
