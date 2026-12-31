@echo off
:: Used by the other scripts: sets NOTES_DIR and STOP_FILE to what the recorder uses.
:: The recorder writes them to acr_paths.txt when it starts. Without that file: the defaults.
set "DEFAULT_DIR=%APPDATA%\acr_telemetry"
set "DEFAULT_STOP=%DEFAULT_DIR%\acr_stop"
set "NOTES_DIR=%DEFAULT_DIR%"
set "STOP_FILE=%DEFAULT_STOP%"
if not exist "%DEFAULT_DIR%\acr_paths.txt" exit /b 0
:: The file is UTF-8.
chcp 65001 >nul
for /f "usebackq tokens=1,* delims==" %%A in ("%DEFAULT_DIR%\acr_paths.txt") do (
    if "%%A"=="notes_dir" set "NOTES_DIR=%%B"
    if "%%A"=="stop_file" set "STOP_FILE=%%B"
)
exit /b 0
