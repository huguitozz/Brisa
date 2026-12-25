Unicode True
!include "MUI2.nsh"
!include "x64.nsh"
Name "Brisa"
OutFile "Brisa-Instalar-x64.exe"
InstallDir "$LOCALAPPDATA\Programs\Brisa"
RequestExecutionLevel user
SetCompressor /SOLID lzma
Icon "assets\brisa.ico"
UninstallIcon "assets\brisa.ico"
VIProductVersion "1.6.12.0"
VIAddVersionKey "ProductName" "Brisa"
VIAddVersionKey "FileDescription" "Instalar Brisa"
VIAddVersionKey "FileVersion" "1.6.12"
VIAddVersionKey "LegalCopyright" "Brisa"
!define MUI_ICON "assets\brisa.ico"
!define MUI_UNICON "assets\brisa.ico"
!define MUI_WELCOMEPAGE_TITLE "Instalar Brisa"
!define MUI_WELCOMEPAGE_TEXT "Correo y documentos para Windows.$\r$\n$\r$\nBrisa se instalará para tu usuario y aparecerá en Inicio. Si ya tienes Brisa abierta, ciérrala antes de continuar.$\r$\n$\r$\nLos datos se guardan por separado y se conservan al desinstalar."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\Brisa.exe"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Spanish"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Brisa"
Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Se necesita Windows de 64 bits."
    Abort
  ${EndIf}
FunctionEnd
Section "Brisa y menú Inicio" Main
 SectionIn RO
 SetShellVarContext current
 SetOutPath "$INSTDIR"
 IfSilent 0 ready
 StrCpy $0 100
 wait_exit:
 IfFileExists "$INSTDIR\Brisa.exe" 0 ready
 ClearErrors
 FileOpen $1 "$INSTDIR\Brisa.exe" a
 IfErrors locked
 FileClose $1
 Goto ready
 locked:
 Sleep 100
 IntOp $0 $0 - 1
 IntCmp $0 0 failed failed wait_exit
 failed:
 SetErrorLevel 1
 Abort
 ready:
 SetOverwrite on
 File /oname=Brisa.exe "target\x86_64-pc-windows-gnu\release\brisa.exe"
 File "Guia-Brisa.txt"
 File "TERCEROS.txt"
 File /oname=Fuentes.txt "fonts\LICENSE.txt"
 WriteUninstaller "$INSTDIR\Desinstalar.exe"
 CreateDirectory "$SMPROGRAMS\Brisa"
 CreateShortcut "$SMPROGRAMS\Brisa\Brisa.lnk" "$INSTDIR\Brisa.exe"
 CreateShortcut "$SMPROGRAMS\Brisa\Guía de Brisa.lnk" "$INSTDIR\Guia-Brisa.txt"
 WriteRegStr HKCU "${KEY}" "DisplayName" "Brisa"
 WriteRegStr HKCU "${KEY}" "DisplayVersion" "1.6.12"
 WriteRegStr HKCU "${KEY}" "Publisher" "Brisa"
 WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
 WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\Brisa.exe"
 WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\Desinstalar.exe"'
 WriteRegDWORD HKCU "${KEY}" "NoModify" 1
 WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
SectionEnd
Section "Acceso directo en el escritorio" Desktop
 CreateShortcut "$DESKTOP\Brisa.lnk" "$INSTDIR\Brisa.exe"
SectionEnd
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
 !insertmacro MUI_DESCRIPTION_TEXT ${Main} "Instala Brisa y la guía de configuración de correo."
 !insertmacro MUI_DESCRIPTION_TEXT ${Desktop} "Permite abrir Brisa desde tu escritorio."
!insertmacro MUI_FUNCTION_DESCRIPTION_END
Section "Uninstall"
 SetShellVarContext current
 Delete "$INSTDIR\Brisa.exe"
 IfFileExists "$INSTDIR\Brisa.exe" 0 +3
 MessageBox MB_ICONSTOP "Cierra Brisa e inténtalo de nuevo."
 Abort
 Delete "$SMPROGRAMS\Brisa\Brisa.lnk"
 Delete "$SMPROGRAMS\Brisa\Guía de Brisa.lnk"
 RMDir "$SMPROGRAMS\Brisa"
 Delete "$DESKTOP\Brisa.lnk"
 Delete "$INSTDIR\Guia-Brisa.txt"
 Delete "$INSTDIR\TERCEROS.txt"
 Delete "$INSTDIR\Fuentes.txt"
 Delete "$INSTDIR\Desinstalar.exe"
 RMDir "$INSTDIR"
 DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Brisa"
 DeleteRegKey HKCU "${KEY}"
SectionEnd
