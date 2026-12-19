; Island Desktop Utility — Public Windows NSIS Installer, Updater & Uninstaller
; Per-user installation (%LOCALAPPDATA%\Programs\Island) with private user data (%APPDATA%\Island)

Unicode True
SetCompressor /SOLID lzma

!ifndef PRODUCT_NAME
  !define PRODUCT_NAME "Island"
!endif
!ifndef PRODUCT_VERSION
  !define PRODUCT_VERSION "1.3.10"
!endif
!ifndef PRODUCT_PUBLISHER
  !define PRODUCT_PUBLISHER "Island"
!endif
!ifndef SOURCE_EXE
  !define SOURCE_EXE "..\src-tauri\target\release\island.exe"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "Island-1.3.10-Setup.exe"
!endif

!define UNINSTALL_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Island"
!define AUTOSTART_REG_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define STARTUP_APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
!define WV2_CLIENT_GUID "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define WV2_DOWNLOAD_URL "https://go.microsoft.com/fwlink/p/?LinkId=2124703"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "Sections.nsh"

Var IS_UPDATE
Var OLD_VER
Var LEGACY_EXE_CLEANUP
Var WELCOME_TITLE
Var WELCOME_TEXT
Var FINISH_TITLE
Var FINISH_TEXT

Name "${PRODUCT_NAME} ${PRODUCT_VERSION}"
Caption "${PRODUCT_NAME} ${PRODUCT_VERSION} Setup"
UninstallCaption "Uninstall ${PRODUCT_NAME}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\Island"
InstallDirRegKey HKCU "${UNINSTALL_REG_KEY}" "InstallLocation"
RequestExecutionLevel user
ShowInstDetails show
ShowUnInstDetails show

VIProductVersion "${PRODUCT_VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "${PRODUCT_NAME}"
VIAddVersionKey /LANG=1033 "CompanyName" "${PRODUCT_PUBLISHER}"
VIAddVersionKey /LANG=1033 "FileDescription" "${PRODUCT_NAME} Installer & Updater"
VIAddVersionKey /LANG=1033 "FileVersion" "${PRODUCT_VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductVersion" "${PRODUCT_VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "${PRODUCT_PUBLISHER}"

!define MUI_ICON "..\src-tauri\icons\icon.ico"
!define MUI_UNICON "..\src-tauri\icons\icon.ico"
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "$WELCOME_TITLE"
!define MUI_WELCOMEPAGE_TEXT "$WELCOME_TEXT"
!define MUI_COMPONENTSPAGE_TEXT_TOP "Choose which ${PRODUCT_NAME} components and integrations you would like to include."

!define MUI_FINISHPAGE_TITLE "$FINISH_TITLE"
!define MUI_FINISHPAGE_TEXT "$FINISH_TEXT"
!define MUI_FINISHPAGE_RUN "$INSTDIR\Island.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${PRODUCT_NAME} now"

!define MUI_UNCONFIRMPAGE_TEXT_TOP "This will remove the ${PRODUCT_NAME} desktop application, shortcuts, and Windows startup entry from your computer.$\r$\n$\r$\nDuring uninstall, you can choose whether to keep or remove your saved settings and captures."
!define MUI_UNFINISHPAGE_TITLE "${PRODUCT_NAME} has been uninstalled"
!define MUI_UNFINISHPAGE_TEXT "${PRODUCT_NAME} has been cleanly removed from your computer."

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_PRE DirPagePre
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_UNPAGE_FINISH

!insertmacro MUI_LANGUAGE "English"

Function CheckWebView2Runtime
  StrCpy $0 ""
  SetRegView 64
  ReadRegStr $0 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WV2_CLIENT_GUID}" "pv"
  ${If} $0 == ""
    SetRegView 32
    ReadRegStr $0 HKLM "SOFTWARE\Microsoft\EdgeUpdate\Clients\${WV2_CLIENT_GUID}" "pv"
  ${EndIf}
  SetRegView 32
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\${WV2_CLIENT_GUID}" "pv"
  ${EndIf}
  ${If} $0 == ""
  ${OrIf} $0 == "0.0.0.0"
    IfSilent skip_wv2_install
    MessageBox MB_YESNO|MB_ICONQUESTION "${PRODUCT_NAME} requires the Microsoft Edge WebView2 Runtime, which was not found on this PC.$\r$\n$\r$\nWould you like Setup to download and install it automatically now?" IDNO skip_wv2_install
      DetailPrint "Downloading Microsoft Edge WebView2 Runtime..."
      NSISdl::download "${WV2_DOWNLOAD_URL}" "$TEMP\MicrosoftEdgeWebView2Setup.exe"
      Pop $1
      ${If} $1 == "success"
        DetailPrint "Installing Microsoft Edge WebView2 Runtime..."
        ExecWait '"$TEMP\MicrosoftEdgeWebView2Setup.exe" /install'
        Delete "$TEMP\MicrosoftEdgeWebView2Setup.exe"
      ${EndIf}
    skip_wv2_install:
  ${EndIf}
FunctionEnd

Section "Island Desktop App (required)" SecCore
  SectionIn RO

  ${If} $IS_UPDATE == "1"
    DetailPrint "Updating existing Island installation ($OLD_VER -> ${PRODUCT_VERSION})..."
  ${Else}
    DetailPrint "Preparing clean installation of Island ${PRODUCT_VERSION}..."
  ${EndIf}

  DetailPrint "Closing any running Island processes..."
  nsExec::ExecToStack 'taskkill /F /T /IM Island.exe'
  Pop $0
  Pop $1
  Sleep 800

  ; Wait up to ~3s for Windows/WebView2 handles on Island.exe to release before replacing it
  ${If} ${FileExists} "$INSTDIR\Island.exe"
    StrCpy $R2 0
    ${DoWhile} $R2 < 6
      ClearErrors
      Delete "$INSTDIR\Island.exe"
      ${IfNot} ${FileExists} "$INSTDIR\Island.exe"
        ${ExitDo}
      ${EndIf}
      nsExec::ExecToStack 'taskkill /F /T /IM Island.exe'
      Pop $0
      Pop $1
      Sleep 500
      IntOp $R2 $R2 + 1
    ${Loop}
  ${EndIf}

  Call CheckWebView2Runtime

  SetOverwrite on
  SetOutPath "$INSTDIR"
  File "/oname=Island.exe" "${SOURCE_EXE}"

  ; Clear stale WebView2 HTTP/JS caches on update so updated UI scripts always load cleanly
  ; (Preserves %APPDATA%\Island user data: settings.json, island.db, captures, recordings, attachments)
  ${If} $IS_UPDATE == "1"
    DetailPrint "Refreshing WebView2 script cache after update..."
    Delete "$APPDATA\Island\agent_hook.json"
    Delete "$LOCALAPPDATA\Island\WebView2\WebView2Loader.dll"
    RMDir /r "$LOCALAPPDATA\Island\WebView2\EBWebView\Default\Cache"
    RMDir /r "$LOCALAPPDATA\Island\WebView2\EBWebView\Default\Code Cache"
    RMDir /r "$LOCALAPPDATA\Island\WebView2\EBWebView\Default\GPUCache"
    RMDir /r "$LOCALAPPDATA\Island\WebView2\EBWebView\Default\DawnCache"
    RMDir /r "$LOCALAPPDATA\Island\WebView2\EBWebView\Default\DawnGraphiteCache"
    RMDir /r "$LOCALAPPDATA\Island\WebView2\EBWebView\Default\DawnWebGPUCache"
    RMDir /r "$LOCALAPPDATA\app.island.desktop\EBWebView\Default\Cache"
    RMDir /r "$LOCALAPPDATA\app.island.desktop\EBWebView\Default\Code Cache"
    RMDir /r "$LOCALAPPDATA\app.island.desktop\EBWebView\Default\GPUCache"
    RMDir /r "$LOCALAPPDATA\app.island.desktop\EBWebView\Default\DawnCache"
    RMDir /r "$LOCALAPPDATA\app.island.desktop\EBWebView\Default\DawnGraphiteCache"
    RMDir /r "$LOCALAPPDATA\app.island.desktop\EBWebView\Default\DawnWebGPUCache"
  ${EndIf}

  ${If} $LEGACY_EXE_CLEANUP == "1"
    Delete "$LOCALAPPDATA\Island\Island.exe"
    Delete "$LOCALAPPDATA\Island\Uninstall.exe"
    RMDir "$LOCALAPPDATA\Island"
  ${EndIf}

  ; Keep explicit portable mode intact if user chose portable.txt, otherwise keep install dir clean
  ${If} ${FileExists} "$INSTDIR\portable.txt"
    ; Keep explicit portable configuration untouched
  ${ElseIf} ${FileExists} "$INSTDIR\runtime-data\*.*"
    DetailPrint "Cleaning legacy in-folder runtime-data..."
    RMDir /r "$INSTDIR\runtime-data"
  ${EndIf}

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${PRODUCT_NAME}"
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk" "$INSTDIR\Island.exe" "" "$INSTDIR\Island.exe" 0
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0

  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayName" "${PRODUCT_NAME}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayVersion" "${PRODUCT_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "Publisher" "${PRODUCT_PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "DisplayIcon" "$INSTDIR\Island.exe,0"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_REG_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINSTALL_REG_KEY}" "EstimatedSize" $0
SectionEnd

Section "Desktop Shortcut" SecDesktop
  CreateShortcut "$DESKTOP\${PRODUCT_NAME}.lnk" "$INSTDIR\Island.exe" "" "$INSTDIR\Island.exe" 0
SectionEnd

Section "Start with Windows" SecAutostart
  WriteRegStr HKCU "${AUTOSTART_REG_KEY}" "Island" '"$INSTDIR\Island.exe"'
  WriteRegBin HKCU "${STARTUP_APPROVED_KEY}" "Island" 020000000000000000000000
SectionEnd

LangString DESC_SecCore ${LANG_ENGLISH} "Installs the standalone ${PRODUCT_NAME} ${PRODUCT_VERSION} application and Start Menu shortcuts."
LangString DESC_SecDesktop ${LANG_ENGLISH} "Places a convenient ${PRODUCT_NAME} shortcut on your Windows Desktop."
LangString DESC_SecAutostart ${LANG_ENGLISH} "Automatically starts ${PRODUCT_NAME} in the background whenever you sign in to Windows."

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} $(DESC_SecCore)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} $(DESC_SecDesktop)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} $(DESC_SecAutostart)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Function .onInit
  StrCpy $IS_UPDATE "0"
  StrCpy $OLD_VER ""
  StrCpy $LEGACY_EXE_CLEANUP "0"

  ReadRegStr $OLD_VER HKCU "${UNINSTALL_REG_KEY}" "DisplayVersion"

  ${If} $INSTDIR == "$LOCALAPPDATA\Island"
    ${If} ${FileExists} "$LOCALAPPDATA\Island\Island.exe"
      StrCpy $LEGACY_EXE_CLEANUP "1"
      StrCpy $IS_UPDATE "1"
    ${EndIf}
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Island"
  ${EndIf}

  ${If} ${FileExists} "$INSTDIR\Island.exe"
    StrCpy $IS_UPDATE "1"
  ${ElseIf} $OLD_VER != ""
  ${AndIf} $LEGACY_EXE_CLEANUP == "1"
    StrCpy $IS_UPDATE "1"
  ${EndIf}

  ${If} $IS_UPDATE == "1"
    ${If} $OLD_VER == ""
      StrCpy $OLD_VER "earlier version"
    ${EndIf}

    IfSilent skip_update_prompt
      ${If} $OLD_VER == "${PRODUCT_VERSION}"
        MessageBox MB_YESNO|MB_ICONQUESTION "${PRODUCT_NAME} (${PRODUCT_VERSION}) is already installed at:$\r$\n$INSTDIR$\r$\n$\r$\nWould you like to update / repair this installation?$\r$\nYour settings, hotkeys, clipboard history, and captures will be kept safely." IDYES skip_update_prompt
          Abort
      ${Else}
        MessageBox MB_YESNO|MB_ICONQUESTION "An existing installation of ${PRODUCT_NAME} ($OLD_VER) was detected at:$\r$\n$INSTDIR$\r$\n$\r$\nWould you like to update it to ${PRODUCT_NAME} ${PRODUCT_VERSION}?$\r$\nAll of your existing settings, hotkeys, clipboard history, and captures will be preserved." IDYES skip_update_prompt
          Abort
      ${EndIf}
    skip_update_prompt:

    ; Preserve existing autostart preference if user already configured it
    ReadRegStr $0 HKCU "${AUTOSTART_REG_KEY}" "Island"
    ${If} $0 == ""
      !insertmacro UnselectSection ${SecAutostart}
    ${Else}
      !insertmacro SelectSection ${SecAutostart}
    ${EndIf}

    StrCpy $WELCOME_TITLE "Update ${PRODUCT_NAME} to ${PRODUCT_VERSION}"
    StrCpy $WELCOME_TEXT "Setup detected ${PRODUCT_NAME} ($OLD_VER) on your computer and will update it at:$\r$\n$INSTDIR$\r$\n$\r$\nYour settings, hotkeys, clipboard history, and captures will stay intact.$\r$\n$\r$\nClick Next to begin the update."
    StrCpy $FINISH_TITLE "${PRODUCT_NAME} has been updated to ${PRODUCT_VERSION}"
    StrCpy $FINISH_TEXT "Your installation has been updated with the latest features and fixes while preserving your existing data."
  ${Else}
    StrCpy $WELCOME_TITLE "Welcome to ${PRODUCT_NAME} ${PRODUCT_VERSION} Setup"
    StrCpy $WELCOME_TEXT "${PRODUCT_NAME} places live media, notifications, weather, clipboard history, AI chat, screenshots, voice dictation, and agent controls at the top of your screen.$\r$\n$\r$\nYour personal settings, history, and captures stay private in your Windows profile (%APPDATA%\Island).$\r$\n$\r$\nClick Next to continue."
    StrCpy $FINISH_TITLE "${PRODUCT_NAME} ${PRODUCT_VERSION} is ready"
    StrCpy $FINISH_TEXT "${PRODUCT_NAME} has been installed on your computer.$\r$\n$\r$\nHover at the top-center of your screen or press Ctrl+Alt+Space anytime to open ${PRODUCT_NAME}."
  ${EndIf}
FunctionEnd

Function DirPagePre
  ${If} $IS_UPDATE == "1"
    Abort
  ${EndIf}
FunctionEnd

!insertmacro un.GetParameters
!insertmacro un.GetOptions

Section "Uninstall"
  DetailPrint "Stopping any running Island processes..."
  nsExec::ExecToStack 'taskkill /F /T /IM Island.exe'
  Pop $0
  Pop $1
  Sleep 800

  DetailPrint "Removing application files..."
  Delete "$INSTDIR\Island.exe"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DetailPrint "Removing shortcuts and startup integration..."
  Delete "$DESKTOP\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk"
  RMDir "$SMPROGRAMS\${PRODUCT_NAME}"

  DeleteRegValue HKCU "${AUTOSTART_REG_KEY}" "Island"
  DeleteRegValue HKCU "${STARTUP_APPROVED_KEY}" "Island"
  DeleteRegKey HKCU "${UNINSTALL_REG_KEY}"

  nsExec::ExecToStack 'netsh advfirewall firewall delete rule name="Island Phone Drop"'
  Pop $0
  Pop $1

  DetailPrint "Clearing temporary WebView2 browser cache..."
  RMDir /r "$LOCALAPPDATA\Island\WebView2"
  RMDir "$LOCALAPPDATA\Island"
  RMDir /r "$LOCALAPPDATA\app.island.desktop"

  ${un.GetParameters} $R0
  ClearErrors
  ${un.GetOptions} $R0 "/PURGEDATA" $R1
  ${IfNot} ${Errors}
    DetailPrint "Removing personal user data from $APPDATA\Island..."
    RMDir /r "$APPDATA\Island"
  ${Else}
    IfSilent skip_data_prompt
    ${If} ${FileExists} "$APPDATA\Island\*.*"
      MessageBox MB_YESNO|MB_ICONQUESTION "Would you also like to remove your saved ${PRODUCT_NAME} settings, clipboard history, captures, and attachments in $APPDATA\Island?$\r$\n$\r$\nSelect No to keep them for future installs." IDNO skip_data_prompt
        DetailPrint "Removing personal user data from $APPDATA\Island..."
        RMDir /r "$APPDATA\Island"
    ${EndIf}
    skip_data_prompt:
  ${EndIf}
SectionEnd
