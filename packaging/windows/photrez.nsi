Unicode true
ManifestDPIAware true
ManifestDPIAwareness PerMonitorV2
SetCompressor /SOLID lzma
RequestExecutionLevel user

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef VERSION
  !error "VERSION must be defined via -DVERSION=<semver>"
!endif
!ifndef BINARY_PATH
  !error "BINARY_PATH must be defined via -DBINARY_PATH=<path>"
!endif
!ifndef ROOT_DIR
  !error "ROOT_DIR must be defined via -DROOT_DIR=<path>"
!endif
!ifndef OUTPUT_FILE
  !error "OUTPUT_FILE must be defined via -DOUTPUT_FILE=<path>"
!endif

Name "Photrez ${VERSION}"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\Photrez"
BrandingText "Photrez ${VERSION}"

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Photrez"
!define MUI_ICON "${ROOT_DIR}\crates\photrez\assets\icons\icon.ico"
!define MUI_UNICON "${ROOT_DIR}\crates\photrez\assets\icons\icon.ico"
!define MUI_ABORTWARNING

!define MUI_FINISHPAGE_RUN "$INSTDIR\photrez.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Photrez"
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Create Desktop shortcut"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateDesktopShortcut

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${ROOT_DIR}\LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

!macro CHECK_RUNNING prefix
Function ${prefix}CheckPhotrezRunning
  check_loop:
    nsExec::ExecToStack '"$SYSDIR\tasklist.exe" /FI "IMAGENAME eq photrez.exe" /FO CSV /NH'
    Pop $0
    Pop $1
    StrCpy $2 $1 13
    StrCmp $2 '"photrez.exe"' is_running not_running
  is_running:
    IfSilent 0 prompt_user
      SetErrorLevel 1
      Abort
    prompt_user:
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION \
        "Photrez is currently running. Please close Photrez and click Retry to continue, or Cancel to exit." \
        IDRETRY check_loop
      Abort
  not_running:
FunctionEnd
!macroend

!insertmacro CHECK_RUNNING ""
!insertmacro CHECK_RUNNING "un."

Function .onInit
  Call CheckPhotrezRunning
  ; Reuse a prior custom install directory unless overridden via /D=, and migrate legacy v0.1.0 installs away from the cache directory.
  ${If} $INSTDIR == "$LOCALAPPDATA\Programs\Photrez"
    ReadRegStr $0 HKCU "${UNINST_KEY}" "InstallLocation"
    StrCpy $1 $0 1
    ${If} $1 == '"'
      StrCpy $0 $0 "" 1
    ${EndIf}
    StrCpy $1 $0 1 -1
    ${If} $1 == '"'
      StrCpy $0 $0 -1
    ${EndIf}
    StrCpy $1 $0 1 -1
    ${If} $1 == '\'
      StrCpy $0 $0 -1
    ${EndIf}
    ${If} $0 != ""
    ${AndIf} $0 != "$LOCALAPPDATA\Photrez"
      StrCpy $INSTDIR $0
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onVerifyInstDir
  ; Keep install files separate from the %LOCALAPPDATA%\photrez cache and autosave directory.
  ${If} $INSTDIR == "$LOCALAPPDATA\Photrez"
  ${OrIf} $INSTDIR == "$LOCALAPPDATA\Photrez\"
    Abort
  ${EndIf}
FunctionEnd

Function CreateDesktopShortcut
  CreateShortcut "$DESKTOP\Photrez.lnk" "$INSTDIR\photrez.exe" "" "$INSTDIR\photrez.exe" 0
FunctionEnd

Section "Install"
  Call CheckPhotrezRunning

  ${If} $INSTDIR == "$LOCALAPPDATA\Photrez"
  ${OrIf} $INSTDIR == "$LOCALAPPDATA\Photrez\"
    SetErrorLevel 1
    Abort
  ${EndIf}

  SetOutPath "$INSTDIR"
  File "/oname=photrez.exe" "${BINARY_PATH}"
  File "${ROOT_DIR}\LICENSE"
  File "${ROOT_DIR}\NOTICE"
  File "${ROOT_DIR}\THIRD_PARTY.md"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Remove legacy v0.1.0 top-level Start Menu shortcut and refresh any existing Desktop shortcut.
  Delete "$SMPROGRAMS\Photrez.lnk"
  ${If} ${FileExists} "$DESKTOP\Photrez.lnk"
    CreateShortcut "$DESKTOP\Photrez.lnk" "$INSTDIR\photrez.exe" "" "$INSTDIR\photrez.exe" 0
  ${EndIf}

  CreateDirectory "$SMPROGRAMS\Photrez"
  CreateShortcut "$SMPROGRAMS\Photrez\Photrez.lnk" "$INSTDIR\photrez.exe" "" "$INSTDIR\photrez.exe" 0
  CreateShortcut "$SMPROGRAMS\Photrez\Uninstall Photrez.lnk" "$INSTDIR\uninstall.exe"

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "Photrez"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\photrez.exe,0"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Photrez contributors"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" "$0"
  WriteRegStr HKCU "${UNINST_KEY}" "URLInfoAbout" "https://photrez.github.io"
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1

  ; Associate .ptz project files with Photrez in HKCU (no elevation required).
  WriteRegStr HKCU "Software\Classes\.ptz" "" "Photrez.Project"
  WriteRegStr HKCU "Software\Classes\.ptz" "Content Type" "application/x-photrez"
  WriteRegStr HKCU "Software\Classes\.ptz\OpenWithProgids" "Photrez.Project" ""
  WriteRegStr HKCU "Software\Classes\Photrez.Project" "" "Photrez Project"
  WriteRegStr HKCU "Software\Classes\Photrez.Project\DefaultIcon" "" '"$INSTDIR\photrez.exe",0'
  WriteRegStr HKCU "Software\Classes\Photrez.Project\shell\open\command" "" '"$INSTDIR\photrez.exe" "%1"'

  ; Register "Open with" for supported raster formats without overriding user defaults.
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe" "FriendlyAppName" "Photrez"
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\DefaultIcon" "" '"$INSTDIR\photrez.exe",0'
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\shell\open\command" "" '"$INSTDIR\photrez.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\SupportedTypes" ".ptz" ""
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\SupportedTypes" ".png" ""
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\SupportedTypes" ".jpg" ""
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\SupportedTypes" ".jpeg" ""
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\SupportedTypes" ".webp" ""
  WriteRegStr HKCU "Software\Classes\Applications\photrez.exe\SupportedTypes" ".bmp" ""

  ; SHCNE_ASSOCCHANGED refreshes Explorer file icons immediately.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Function un.onInit
  Call un.CheckPhotrezRunning
FunctionEnd

Section "Uninstall"
  Call un.CheckPhotrezRunning

  Delete "$INSTDIR\photrez.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE"
  Delete "$INSTDIR\THIRD_PARTY.md"
  Delete "$INSTDIR\uninstall.exe"
  ; Remove only if empty; never touch %APPDATA%\photrez or %LOCALAPPDATA%\photrez.
  RMDir "$INSTDIR"

  Delete "$DESKTOP\Photrez.lnk"
  Delete "$SMPROGRAMS\Photrez\Photrez.lnk"
  Delete "$SMPROGRAMS\Photrez\Uninstall Photrez.lnk"
  RMDir "$SMPROGRAMS\Photrez"

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\Classes\Photrez.Project"
  DeleteRegKey HKCU "Software\Classes\Applications\photrez.exe"
  DeleteRegValue HKCU "Software\Classes\.ptz\OpenWithProgids" "Photrez.Project"
  DeleteRegKey /ifempty HKCU "Software\Classes\.ptz\OpenWithProgids"
  ReadRegStr $0 HKCU "Software\Classes\.ptz" ""
  ${If} $0 == "Photrez.Project"
    DeleteRegValue HKCU "Software\Classes\.ptz" ""
    DeleteRegValue HKCU "Software\Classes\.ptz" "Content Type"
    DeleteRegKey /ifempty HKCU "Software\Classes\.ptz"
  ${EndIf}

  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd
