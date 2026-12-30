@echo off
:: Signals acr_recorder to stop by creating the stop file. Does not touch acr_notes. Bind to a game controller button for in-game stop.
:: The default stop file is always written too, since other tools (acr_motec) also use it.
setlocal
call "%~dp0acr_paths.bat"
mkdir "%DEFAULT_DIR%" 2>nul
echo. > "%DEFAULT_STOP%"
if /i not "%STOP_FILE%"=="%DEFAULT_STOP%" echo. > "%STOP_FILE%"
