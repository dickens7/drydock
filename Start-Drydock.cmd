@echo off
cd /d "%~dp0"
powershell.exe -NoProfile -File "%~dp0Start-Drydock.ps1" %*
