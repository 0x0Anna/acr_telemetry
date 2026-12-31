@echo off
:: Marks the run as aborted ("#marker aborted#", for a crash, offtrack etc.), then stops the recording.
call "%~dp0acr_marker.bat" aborted
call "%~dp0acr_stop.bat"
