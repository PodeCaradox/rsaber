@echo off
setlocal EnableExtensions
title rsaber: import Beat Saber assets (bring your own)
call "%~dp0_common.cmd"

rem Imports environments, note/saber models, sounds, menu art and (optional) custom sabers
rem from YOUR OWN Beat Saber installation into frame-data\environments. Personal use only.

set "BS=%~1"
if not defined BS set "BS=%BS_DEFAULT%"
if not exist "%BS%\Beat Saber_Data" (
    echo Beat Saber was not found in: %BS%
    set /p "BS=Path to your Beat Saber folder (the one with Beat Saber.exe): "
)
if not exist "%BS%\Beat Saber_Data" (
    echo Beat Saber was not found in: %BS%
    goto end
)
if not defined PY (
    echo Python 3 was not found. Install it from python.org (with "Add to PATH"^), then run: py -3 -m pip install pillow
    goto end
)

if not exist "%DATA%\environments" mkdir "%DATA%\environments"
echo Importing all environments from %BS% ... (takes a few minutes)
%PY% "%REPO%\tools\bs_env_import\bs_env_import.py" "%BS%" "%DATA%\environments" --all

rem Custom sabers (.saber files): CustomSabers folder of the installation or frame-data\sabers.
for %%S in ("%BS%\CustomSabers" "%DATA%\sabers") do (
    if exist "%%~S\*.saber" (
        echo.
        echo Importing custom sabers from %%~S ...
        %PY% "%REPO%\tools\saber_import\saber_import.py" "%%~S" "%DATA%\environments"
    )
)

echo.
echo Done. Next: 3-install-on-frame.cmd

:end
echo.
pause
