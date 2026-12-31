@echo off
:: Marks this moment of the recording: acr_marker.bat TAG, for example: acr_marker.bat jump
:: Appends real time + recording elapsed time + "#marker TAG#" to acr_notes in the recorder's notes folder.
:: Does NOT stop the recording. Bind it to a Stream Deck key or a controller button.
setlocal
set "TAG=%~1"
if "%TAG%"=="" (
    echo Usage: acr_marker.bat TAG
    exit /b 1
)
call "%~dp0acr_paths.bat"
mkdir "%NOTES_DIR%" 2>nul
for /f "usebackq delims=" %%T in (`powershell -NoProfile -Command "Get-Date -Format 'yyyy-MM-dd HH:mm:ss'"`) do set RT=%%T
set "ELAPSED=0"
if exist "%NOTES_DIR%\acr_elapsed_secs" for /f "usebackq delims=" %%E in ("%NOTES_DIR%\acr_elapsed_secs") do set ELAPSED=%%E
echo [%RT%] [elapsed %ELAPSED%s] #marker %TAG%#>> "%NOTES_DIR%\acr_notes"
