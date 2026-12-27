@echo off
setlocal EnableExtensions

rem Double-click launcher for the native Rust calculator.
rem The web target cannot use raw game archives directly; native and web both
rem require generated .prmap files. Missing packs are downloaded from the
rem repository's official maps-v1.9.0.1 release by the helper below.

set "ROOT=%~dp0"
set "MAPS=%ROOT%packed_maps"

if not exist "%MAPS%\manifest.json" goto download_maps
dir /b /a-d "%MAPS%\*.prmap" >nul 2>&1
if errorlevel 1 goto download_maps
goto maps_ready

:download_maps
echo.
echo Processed map data is missing. Downloading the official map pack...
powershell -NoProfile -ExecutionPolicy Bypass -File "%ROOT%scripts\download-map-pack.ps1" -Destination "%MAPS%"
if errorlevel 1 goto map_error

if not exist "%MAPS%\manifest.json" goto map_error
dir /b /a-d "%MAPS%\*.prmap" >nul 2>&1
if errorlevel 1 goto map_error
goto maps_ready

:map_error
    echo.
    echo PR Mortar Calculator cannot start: processed map data is unavailable.
    echo Expected a valid manifest and .prmap files in:
    echo   "%MAPS%"
    echo.
    echo Check your internet connection or download pr-maps-pack.zip from the
    echo maps-v1.9.0.1 release and extract its packed_maps folder here.
    echo.
    pause
    exit /b 1

:maps_ready

where cargo >nul 2>&1
if errorlevel 1 (
    echo.
    echo Rust Cargo was not found on PATH.
    echo Install Rust, reopen this window, and double-click this launcher again.
    echo.
    pause
    exit /b 1
)

pushd "%ROOT%"
echo Starting PR Mortar Calculator...
cargo run --release --locked -p pr-app --bin pr-mortar -- --maps "%MAPS%"
set "EXIT_CODE=%ERRORLEVEL%"
popd

if not "%EXIT_CODE%"=="0" (
    echo.
    echo PR Mortar Calculator exited with code %EXIT_CODE%.
    pause
)
exit /b %EXIT_CODE%
