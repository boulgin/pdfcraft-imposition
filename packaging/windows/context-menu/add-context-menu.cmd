@echo off
chcp 65001 >nul
setlocal
rem PdfCraft Imposition: Explorer context menu for a build that wasn't installed (portable copy
rem or cargo build). Adds, for the current user only, the items the installer adds:
rem   "Объединить в PdfCraft" - every selected PDF goes to the Combine files tab of one PdfCraft
rem   "Открыть в PdfCraft"    - opens the PDFs as tabs
rem Put this file next to pdfcraft.exe, or pass the path to pdfcraft.exe as the argument.
rem Windows 11 shows them under "Show more options" (Shift+F10).

set "EXE=%~1"
if "%EXE%"=="" set "EXE=%~dp0pdfcraft.exe"
if not exist "%EXE%" (
  echo pdfcraft.exe not found: "%EXE%"
  echo Put this file next to pdfcraft.exe or run: %~nx0 "D:\path\to\pdfcraft.exe"
  pause
  exit /b 1
)
for %%I in ("%EXE%") do set "EXE=%%~fI"

set "KEY=HKCU\Software\Classes\SystemFileAssociations\.pdf\shell"
reg add "%KEY%\PdfCraft.Combine" /ve /d "Объединить в PdfCraft" /f >nul || goto failed
reg add "%KEY%\PdfCraft.Combine" /v Icon /d "\"%EXE%\",0" /f >nul || goto failed
reg add "%KEY%\PdfCraft.Combine" /v MultiSelectModel /d Document /f >nul || goto failed
reg add "%KEY%\PdfCraft.Combine\command" /ve /d "\"%EXE%\" --combine \"%%1\"" /f >nul || goto failed
reg add "%KEY%\PdfCraft.Edit" /ve /d "Открыть в PdfCraft" /f >nul || goto failed
reg add "%KEY%\PdfCraft.Edit" /v Icon /d "\"%EXE%\",0" /f >nul || goto failed
reg add "%KEY%\PdfCraft.Edit" /v MultiSelectModel /d Document /f >nul || goto failed
reg add "%KEY%\PdfCraft.Edit\command" /ve /d "\"%EXE%\" \"%%1\"" /f >nul || goto failed
echo Done: the PDF context menu now opens "%EXE%".
echo Remove it with remove-context-menu.cmd.
pause
exit /b 0

:failed
echo The registry could not be changed.
pause
exit /b 1
