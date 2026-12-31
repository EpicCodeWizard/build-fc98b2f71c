@echo off
rem MSVC env + vcpkg's nasm, then the POSIX build script under Git Bash.
set VS=
for /f "usebackq delims=" %%I in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -version [17^,18^) -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set VS=%%I
call "%VS%\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
if "%NASM_DIR%"=="" set NASM_DIR=%USERPROFILE%\Downloads\vcpkg\downloads\tools\nasm\nasm-2.16.01
rem FFmpeg's asserts carry __FILE__, for headers with the full path: cut this PC's part off
for %%I in ("%~dp0..\third_party\ffmpeg") do set CL=/d1trimfile:"%%~fI\\"
set _CL_=
set PATH=%NASM_DIR%;%PATH%
"C:\Program Files\Git\bin\bash.exe" "%~dp0build_ffmpeg.sh"
