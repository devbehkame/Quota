; The Windows installer: installs Quota for the current user, without admin rights.
;
;   makensis -DVERSION=0.1.2 -DEXE=<Quota.exe> -DOUT=<setup.exe> installer.nsi
;
; It replaces copies installed by earlier versions in place, so the install
; folder, registry entries and command line must stay as they are:
;   /S          no windows (the app updates itself this way)
;   /R          start Quota afterwards, when there are no windows
;   /UPDATE     an update: leave the shortcuts as they are
;   /ARGS ...   arguments to start Quota with (must come last)

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef NAME
  !define NAME "Quota"
!endif
!define APP_ID "com.usagecheck.app"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"
!define SETTINGS_KEY "Software\${NAME}\${NAME}"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

!include MUI2.nsh
!include FileFunc.nsh
!include LogicLib.nsh
!include x64.nsh

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\${NAME}"
InstallDirRegKey HKCU "${SETTINGS_KEY}" ""
RequestExecutionLevel user
BrandingText "${NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "${NAME}"
VIAddVersionKey FileDescription "${NAME} Setup"
VIAddVersionKey CompanyName "${NAME}"
VIAddVersionKey LegalCopyright ""
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"

Var Update
Var Restart
Var Arguments
Var DeleteData

!define MUI_ICON "..\..\app\icons\icon.ico"
!define MUI_UNICON "..\..\app\icons\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${NAME}.exe"
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Create a desktop shortcut"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION AddDesktopShortcut
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
UninstPage custom un.DataPage un.DataPageLeave
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Waits for a running copy to close (the app quits itself before updating),
; then closes it. Leaves 1 in $0 if the program file can still not be replaced.
!macro CloseApp
  ${For} $1 1 40
    StrCpy $0 0
    ${IfNot} ${FileExists} "$INSTDIR\${NAME}.exe"
      ${Break}
    ${EndIf}
    ClearErrors
    FileOpen $2 "$INSTDIR\${NAME}.exe" a
    ${IfNot} ${Errors}
      FileClose $2
      ${Break}
    ${EndIf}
    StrCpy $0 1
    ; Three seconds in, it isn't closing by itself. (Only this user's copies can be closed.)
    ${If} $1 = 12
      nsExec::Exec 'taskkill /F /IM "${NAME}.exe"'
      Pop $2
    ${EndIf}
    Sleep 250
  ${Next}
!macroend

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "${NAME} needs 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  ${GetOptions} $CMDLINE "/UPDATE" $0
  ${IfNot} ${Errors}
    StrCpy $Update 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $CMDLINE "/R" $0
  ${IfNot} ${Errors}
    StrCpy $Restart 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $CMDLINE "/ARGS" $Arguments
  ClearErrors
FunctionEnd

Section
  !insertmacro CloseApp
  ${If} $0 = 1
    MessageBox MB_ICONSTOP "${NAME} is still running. Close it, then run this again." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}

  SetOutPath $INSTDIR
  File "/oname=${NAME}.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${SETTINGS_KEY}" "" $INSTDIR
  WriteRegStr HKCU "${UNINSTALL_KEY}" "MainBinaryName" "${NAME}.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\${NAME}.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" '"$INSTDIR"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K /G=0" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" "$0"

  ${If} $Update != 1
    CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${NAME}.exe"
  ${EndIf}
SectionEnd

Function .onInstSuccess
  ${If} ${Silent}
  ${AndIf} $Restart = 1
    Exec '"$INSTDIR\${NAME}.exe" $Arguments'
  ${EndIf}
FunctionEnd

Function AddDesktopShortcut
  CreateShortcut "$DESKTOP\${NAME}.lnk" "$INSTDIR\${NAME}.exe"
FunctionEnd

; -------------------------------------------------------------- uninstalling

Var DataCheckbox

Function un.DataPage
  !insertmacro MUI_HEADER_TEXT "Uninstall ${NAME}" "Remove ${NAME} from your computer."
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 24u "${NAME} will be removed from $INSTDIR."
  Pop $0
  ${NSD_CreateCheckbox} 0 30u 100% 12u "Also delete my accounts and settings"
  Pop $DataCheckbox
  nsDialogs::Show
FunctionEnd

Function un.DataPageLeave
  ${NSD_GetState} $DataCheckbox $DeleteData
FunctionEnd

Section Uninstall
  !insertmacro CloseApp
  ${If} $0 = 1
    MessageBox MB_ICONSTOP "${NAME} is still running. Close it, then run this again." /SD IDOK
    SetErrorLevel 1
    Abort
  ${EndIf}

  Delete "$INSTDIR\${NAME}.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${NAME}.lnk"
  Delete "$DESKTOP\${NAME}.lnk"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  DeleteRegKey HKCU "${SETTINGS_KEY}"
  DeleteRegKey /ifempty HKCU "Software\${NAME}"
  DeleteRegValue HKCU "${RUN_KEY}" "${NAME}"

  ; Never in a silent uninstall: that page isn't shown.
  ${If} $DeleteData = 1
    RMDir /r "$APPDATA\${APP_ID}"
    RMDir /r "$LOCALAPPDATA\${APP_ID}"
  ${EndIf}
SectionEnd
