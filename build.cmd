@echo off
setlocal
pushd "%~dp0" || exit /b 1
where py.exe >nul 2>nul
if errorlevel 1 (
    where python.exe >nul 2>nul
    if errorlevel 1 (
        echo Install Python 3.11.4 or newer. See docs\development.md. 1>&2
        popd
        exit /b 1
    )
    python jffi.py build
) else (
    py -3 jffi.py build
)
set "result=%ERRORLEVEL%"
if "%result%"=="0" echo Built JFFI in gpui\target\release
popd
exit /b %result%
