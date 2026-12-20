@echo off
rem Shared settings of the Windows helper scripts (called by the other scripts).
rem REPO: the rsaber repository, DATA: the folder with the files for the Frame.
for %%I in ("%~dp0..\..\..") do set "REPO=%%~fI"
set "DATA=%REPO%\frame-data"
set "BS_DEFAULT=C:\Program Files (x86)\Steam\steamapps\common\Beat Saber"

set "PY="
where py >nul 2>nul && set "PY=py -3"
if not defined PY where python >nul 2>nul && set "PY=python"
if not defined PY if exist "%USERPROFILE%\anaconda3\python.exe" set "PY=%USERPROFILE%\anaconda3\python.exe"
exit /b 0
