@echo off
setlocal
chcp 65001 >nul 2>&1

echo ============================================================
echo   WHIXPI — Kaynak Koddan Derleme / Build from Source
echo ============================================================
echo.
echo   [1] Portable Derle / Build Portable ZIP (Onerilen / Recommended)
echo   [2] Kurulum (.exe) Derle / Build Windows NSIS Setup (.exe)
echo   [3] Ikisini Birden Derle / Build Both (Portable + Setup)
echo   [4] Sadece Arac Kontrolu / Tool Preflight Check Only
echo   [0] Cikis / Exit
echo.
set /p CHOICE="Seciminiz / Choice [1]: "
if "%CHOICE%"=="" set CHOICE=1

if "%CHOICE%"=="0" goto :eof
if "%CHOICE%"=="1" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" -Target portable
    goto :done
)
if "%CHOICE%"=="2" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" -Target setup
    goto :done
)
if "%CHOICE%"=="3" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" -Target all
    goto :done
)
if "%CHOICE%"=="4" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" -PreflightOnly
    goto :done
)

echo Gecersiz secim / Invalid choice: %CHOICE%
pause
exit /b 1

:done
set RC=%ERRORLEVEL%
echo.
if %RC% NEQ 0 (
    echo [HATA / ERROR] Derleme kodu / Exit code: %RC%
) else (
    echo [TAMAM / OK] Ciktilar dist\ klasorunde hazir.
)
pause
exit /b %RC%
