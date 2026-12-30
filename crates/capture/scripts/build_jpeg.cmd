@echo off
rem Static libjpeg-turbo (TurboJPEG API, NASM SIMD, /MT CRT) into third_party\jpeg-build.
set VS=
for /f "usebackq delims=" %%I in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -version [17^,18^) -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set VS=%%I
call "%VS%\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
if "%NASM_DIR%"=="" set NASM_DIR=%USERPROFILE%\Downloads\vcpkg\downloads\tools\nasm\nasm-2.16.01
if "%JOBS%"=="" set JOBS=8
set CL=
set _CL_=
for %%I in ("%~dp0..\third_party") do set TP=%%~fI
set NASM=%NASM_DIR:\=/%/nasm.exe
cmake -S "%TP%\libjpeg-turbo" -B "%TP%\.jpeg-obj" -G "Visual Studio 17 2022" -A x64 -DENABLE_SHARED=OFF -DENABLE_STATIC=ON -DWITH_TURBOJPEG=ON -DWITH_CRT_DLL=OFF -DREQUIRE_SIMD=ON -DWITH_TOOLS=OFF -DWITH_TESTS=OFF "-DCMAKE_ASM_NASM_COMPILER=%NASM%" "-DCMAKE_INSTALL_PREFIX=%TP%\jpeg-build" || exit /b 1
cmake --build "%TP%\.jpeg-obj" --config Release -j %JOBS% || exit /b 1
rem staged, so a failed build leaves the current libraries alone
if exist "%TP%\jpeg-new-build" rmdir /s /q "%TP%\jpeg-new-build"
cmake --install "%TP%\.jpeg-obj" --config Release --prefix "%TP%\jpeg-new-build" || exit /b 1
if not exist "%TP%\jpeg-new-build\lib\turbojpeg-static.lib" exit /b 1
if not "%STAGE_ONLY%"=="" exit /b 0
if exist "%TP%\jpeg-build" rmdir /s /q "%TP%\jpeg-build"
move "%TP%\jpeg-new-build" "%TP%\jpeg-build" >nul || exit /b 1
