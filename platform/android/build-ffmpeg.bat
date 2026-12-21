@echo off
setlocal
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" goto no_vswhere
for /f "tokens=*" %%i in ('"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath') do set "VSROOT=%%i"
if not defined VSROOT goto no_buildtools
call "%VSROOT%\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1
bash "%~dp0build-ffmpeg.sh" %*
exit /b %errorlevel%
:no_vswhere
echo vswhere not found: %VSWHERE% 1>&2
exit /b 1
:no_buildtools
echo Visual Studio C++ Build Tools not found 1>&2
exit /b 1
