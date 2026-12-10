; Trade-Bot Windows Installer (NSIS)
; Build via: make windows-installer (atau ./scripts/build-windows-installer.sh)
; Install per-user ke %LOCALAPPDATA%\TradeBot agar tidak perlu hak Administrator
; dan file config.json / .env / .trade-bot dapat ditulis secara normal.

!include "MUI2.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif
!ifndef SOURCE_DIR
  !define SOURCE_DIR "dist/windows-portable"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "dist/TradeBot-Setup.exe"
!endif

!define APP_NAME "TradeBot"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\${APP_NAME}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\Start-TradeBot-GUI.bat"
!define MUI_FINISHPAGE_RUN_TEXT "Buka TradeBot Desktop GUI sekarang"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Install"
  SetOutPath "$INSTDIR"
  File "${SOURCE_DIR}/trade-bot.exe"
  File "${SOURCE_DIR}/Start-TradeBot-GUI.bat"
  File "${SOURCE_DIR}/Start-Daemon.bat"
  File "${SOURCE_DIR}/Run-Wizard.bat"
  File "${SOURCE_DIR}/Check-Config.bat"
  File "${SOURCE_DIR}/config.json"
  File "${SOURCE_DIR}/.env.example"
  File "${SOURCE_DIR}/CARA-PAKAI.txt"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\TradeBot GUI.lnk" "$INSTDIR\Start-TradeBot-GUI.bat" "" "$INSTDIR\trade-bot.exe" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Setup Wizard.lnk" "$INSTDIR\Run-Wizard.bat" "" "$INSTDIR\trade-bot.exe" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Check Config.lnk" "$INSTDIR\Check-Config.bat" "" "$INSTDIR\trade-bot.exe" 0
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Cara Pakai.lnk" "$INSTDIR\CARA-PAKAI.txt"
  CreateShortCut "$SMPROGRAMS\${APP_NAME}\Uninstall TradeBot.lnk" "$INSTDIR\Uninstall.exe"

  ; Desktop shortcut
  CreateShortCut "$DESKTOP\TradeBot.lnk" "$INSTDIR\Start-TradeBot-GUI.bat" "" "$INSTDIR\trade-bot.exe" 0

  ; Add/Remove Programs registration (HKCU)
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "TradeBot"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\TradeBot.lnk"
  RMDir /r "$SMPROGRAMS\${APP_NAME}"

  Delete "$INSTDIR\trade-bot.exe"
  Delete "$INSTDIR\Start-TradeBot-GUI.bat"
  Delete "$INSTDIR\Start-Daemon.bat"
  Delete "$INSTDIR\Run-Wizard.bat"
  Delete "$INSTDIR\Check-Config.bat"
  Delete "$INSTDIR\config.json"
  Delete "$INSTDIR\.env.example"
  Delete "$INSTDIR\CARA-PAKAI.txt"
  Delete "$INSTDIR\Uninstall.exe"
  ; Hapus folder install hanya jika kosong (menjaga .env & .trade-bot jika user ingin backup)
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
