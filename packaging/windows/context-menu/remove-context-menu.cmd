@echo off
chcp 65001 >nul
rem Removes the items add-context-menu.cmd added (current user only).
set "KEY=HKCU\Software\Classes\SystemFileAssociations\.pdf\shell"
reg delete "%KEY%\PdfCraft.Combine" /f >nul 2>&1
reg delete "%KEY%\PdfCraft.Edit" /f >nul 2>&1
echo The PdfCraft items are removed from the PDF context menu.
pause
