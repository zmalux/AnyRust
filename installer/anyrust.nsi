; Instalador do AnyRust para Windows. Veja scripts/build-installer.sh.
;
;   makensis -DVERSION=0.6.0 -DEXE=caminho\AnyRust.exe -DOUT=saida.exe anyrust.nsi
;
; Aceita /S para instalar sem perguntas.

Unicode true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"

!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\AnyRust"

Name "AnyRust"
OutFile "${OUT}"
; Não há página para escolher a pasta. Ela precisa ser uma em que só um
; administrador escreve, porque o app pode abrir já com essa permissão.
InstallDir "$PROGRAMFILES64\AnyRust"
RequestExecutionLevel admin
ManifestDPIAware true
BrandingText "AnyRust ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "AnyRust"
VIAddVersionKey "FileDescription" "Instalador do AnyRust"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "AnyRust"

!define MUI_ICON "..\crates\app\assets\icon.ico"
!define MUI_UNICON "..\crates\app\assets\icon.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "lateral.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "lateral.bmp"
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TEXT "Vamos instalar o AnyRust ${VERSION} neste computador.$\r$\n$\r$\nSeu ID, sua senha e suas configurações continuam os mesmos se você já usava o AnyRust nesta conta."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Abrir o AnyRust"
!define MUI_FINISHPAGE_RUN_FUNCTION Open
!define MUI_FINISHPAGE_TEXT "O AnyRust está instalado.$\r$\n$\r$\nPara ele abrir junto com o Windows, entre em Configurações, Geral e conexão."

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"

; Fecha a cópia aberta, para poder trocar o arquivo e liberar a porta. A classe
; evita confundir com uma pasta de mesmo nome aberta no Explorer.
!macro CloseRunning un
Function ${un}CloseRunning
  FindWindow $0 "Window Class" "AnyRust"
  ${If} $0 = 0
    Return
  ${EndIf}
  MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "O AnyRust está aberto e precisa ser fechado. Isso encerra a sessão, se houver uma." /SD IDOK IDOK close
  Abort
close:
  SendMessage $0 16 0 0 /TIMEOUT=3000
  StrCpy $1 0
wait:
  Sleep 250
  FindWindow $0 "Window Class" "AnyRust"
  ${If} $0 = 0
    ; A janela some um pouco antes do programa.
    Sleep 1000
    Return
  ${EndIf}
  IntOp $1 $1 + 1
  IntCmp $1 40 0 wait 0
  MessageBox MB_OK|MB_ICONSTOP "O AnyRust não fechou. Feche por conta própria e tente de novo." /SD IDOK
  Abort
FunctionEnd
!macroend
!insertmacro CloseRunning ""
!insertmacro CloseRunning "un."

; Pelo Explorer, o app abre na conta de quem está usando o computador, mesmo
; que outra pessoa tenha digitado a senha de administrador.
Function Open
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\AnyRust.exe"'
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "O AnyRust precisa do Windows de 64 bits." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
  SetShellVarContext all
  StrCpy $INSTDIR "$PROGRAMFILES64\AnyRust"
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext all
FunctionEnd

Section "AnyRust" Main
  SectionIn RO
  Call CloseRunning
  SetOutPath "$INSTDIR"
  ClearErrors
  File "/oname=AnyRust.exe" "${EXE}"
  ${If} ${Errors}
    MessageBox MB_OK|MB_ICONSTOP "Não foi possível gravar o AnyRust em $INSTDIR." /SD IDOK
    Abort
  ${EndIf}
  WriteUninstaller "$INSTDIR\Desinstalar.exe"
  CreateShortcut "$SMPROGRAMS\AnyRust.lnk" "$INSTDIR\AnyRust.exe"

  WriteRegStr HKLM "${KEY}" "DisplayName" "AnyRust"
  WriteRegStr HKLM "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${KEY}" "DisplayIcon" "$INSTDIR\AnyRust.exe"
  WriteRegStr HKLM "${KEY}" "Publisher" "zmalux"
  WriteRegStr HKLM "${KEY}" "URLInfoAbout" "https://github.com/zmalux/AnyRust"
  WriteRegStr HKLM "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${KEY}" "UninstallString" '"$INSTDIR\Desinstalar.exe"'
  WriteRegStr HKLM "${KEY}" "QuietUninstallString" '"$INSTDIR\Desinstalar.exe" /S'
  WriteRegDWORD HKLM "${KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${KEY}" "NoRepair" 1
  SectionGetSize ${Main} $0
  WriteRegDWORD HKLM "${KEY}" "EstimatedSize" $0

  ; Sem isto, o Windows pergunta na primeira vez, e recusar por engano impede a
  ; conexão pela rede local.
  DetailPrint "Liberando o AnyRust no firewall"
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="AnyRust (instalado)"'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall add rule name="AnyRust (instalado)" dir=in action=allow protocol=UDP program="$INSTDIR\AnyRust.exe"'
  Pop $0
SectionEnd

Section "Atalho na área de trabalho" Desktop
  CreateShortcut "$DESKTOP\AnyRust.lnk" "$INSTDIR\AnyRust.exe"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${Main} "O programa, o atalho no menu Iniciar e a liberação no firewall."
  !insertmacro MUI_DESCRIPTION_TEXT ${Desktop} "Um atalho na área de trabalho."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  Call un.CloseRunning
  ; Tira a tarefa e a chave que abrem o app junto com o Windows.
  nsExec::Exec '"$INSTDIR\AnyRust.exe" --desligar-inicio'
  Pop $0
  nsExec::Exec '"$SYSDIR\netsh.exe" advfirewall firewall delete rule name="AnyRust (instalado)"'
  Pop $0
  Delete "$DESKTOP\AnyRust.lnk"
  Delete "$SMPROGRAMS\AnyRust.lnk"
  Delete "$INSTDIR\AnyRust.exe"
  Delete "$INSTDIR\Desinstalar.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${KEY}"

  SetShellVarContext current
  ${If} ${FileExists} "$APPDATA\AnyRust\identity.bin"
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Apagar também seu ID, sua senha e suas configurações?$\r$\n$\r$\nSe instalar de novo depois, o ID será outro." /SD IDNO IDNO keep
    RMDir /r "$APPDATA\AnyRust"
keep:
  ${EndIf}
SectionEnd
