; Windows installer for the DICOM viewer (NSIS 3, Unicode).
; Built by build-installer.ps1, which passes VERSION, STAGE (folder with the files) and OUTFILE.
; Compile with: makensis /INPUTCHARSET UTF8 /DVERSION=1.0.0 /DSTAGE=... /DOUTFILE=... DicomViewer.nsi

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!ifndef VERSION
  !define VERSION "1.0.0"
!endif
!ifndef STAGE
  !error "STAGE (folder with the files to install) is required"
!endif
!ifndef OUTFILE
  !define OUTFILE "Dicomcraft-neurospine-Setup-${VERSION}.exe"
!endif

!define APPNAME "Dicomcraft-neurospine"
!define APPKEY "DicomViewer"
!define EXE "dicom-viewer.exe"
!define EXE_BASIC "dicom-viewer-basic.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APPKEY}"

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "x64.nsh"

Name "${APPNAME}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APPKEY}"
InstallDirRegKey HKLM "Software\${APPKEY}" "InstallDir"
RequestExecutionLevel admin
BrandingText "${APPNAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1042 "ProductName" "Dicomcraft-neurospine"
VIAddVersionKey /LANG=1042 "CompanyName" "Seon-Jin Yoon"
VIAddVersionKey /LANG=1042 "LegalCopyright" "Copyright (C) 2026 Seon-Jin Yoon. All rights reserved."
VIAddVersionKey /LANG=1042 "LegalTrademarks" "Proprietary. No reverse engineering or modification."
VIAddVersionKey /LANG=1042 "FileDescription" "Dicomcraft-neurospine Setup"
VIAddVersionKey /LANG=1042 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1042 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1042 "Comments" "Not a certified medical device. Analysis module for research use."

!define MUI_ICON "${STAGE}\app.ico"
!define MUI_UNICON "${STAGE}\app.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC

!define MUI_WELCOMEPAGE_TITLE "${APPNAME} ${VERSION} 설치"
!define MUI_WELCOMEPAGE_TEXT "DICOM 영상(CT·MRI 등)을 열어 보고 측정하는 뷰어를 설치합니다.$\r$\n$\r$\n이 프로그램은 의료기기 허가·인증을 받은 제품이 아니며, 분석 모듈은 연구용입니다.$\r$\n$\r$\n[다음]을 눌러 계속하세요."
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_HEADER_TEXT "사용 허가 계약서"
!define MUI_PAGE_HEADER_SUBTEXT "저작자: 윤선진 (Seon-Jin Yoon)"
!define MUI_LICENSEPAGE_TEXT_TOP "이 프로그램은 독점 프리웨어입니다. 아래 사용 허가 계약서에 동의해야 설치할 수 있습니다."
!define MUI_LICENSEPAGE_CHECKBOX
!define MUI_LICENSEPAGE_CHECKBOX_TEXT "사용 허가 계약서에 동의합니다"
!insertmacro MUI_PAGE_LICENSE "${STAGE}\LICENSE.txt"
!define MUI_LICENSEPAGE_TEXT_TOP "설치 전에 아래 안내를 읽어 주세요."
!insertmacro MUI_PAGE_LICENSE "${STAGE}\notice-ko.txt"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "지금 ${APPNAME} 실행"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\README-ko.txt"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "사용 안내 보기"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "Korean"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "이 프로그램은 64비트 Windows에서만 동작합니다."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Function un.onInit
  SetRegView 64
FunctionEnd

Section "${APPNAME} (분석 모듈 포함)" SecMain
  SectionIn RO
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  File "${STAGE}\${EXE}"
  File "${STAGE}\app.ico"
  File "${STAGE}\README-ko.txt"
  File "${STAGE}\notice-ko.txt"
  File "${STAGE}\LICENSE.txt"
  File "${STAGE}\THIRD-PARTY.txt"

  CreateDirectory "$SMPROGRAMS\${APPNAME}"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\app.ico" 0
  CreateShortCut "$SMPROGRAMS\${APPNAME}\사용 안내.lnk" "$INSTDIR\README-ko.txt"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME} 제거.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKLM "Software\${APPKEY}" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "Software\${APPKEY}" "Version" "${VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\app.ico"
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegStr HKLM "${UNINST_KEY}" "Comments" "Not a certified medical device. Analysis module for research use."
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKLM "${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section /o "기본 뷰어판 (분석 모듈 없음, 인증용 구성)" SecBasic
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  File "${STAGE}\${EXE_BASIC}"
  CreateShortCut "$SMPROGRAMS\${APPNAME}\${APPNAME} 기본판.lnk" "$INSTDIR\${EXE_BASIC}" "" "$INSTDIR\app.ico" 0
SectionEnd

Section "바탕 화면 바로 가기" SecDesktop
  SetShellVarContext all
  CreateShortCut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\app.ico" 0
SectionEnd

Section ".dcm 파일 '연결 프로그램'에 추가" SecAssoc
  ; Adds the viewer to "Open with" for .dcm without taking over the existing default program.
  WriteRegStr HKLM "Software\Classes\${APPKEY}.dcm" "" "DICOM 영상"
  WriteRegStr HKLM "Software\Classes\${APPKEY}.dcm\DefaultIcon" "" "$INSTDIR\app.ico"
  WriteRegStr HKLM "Software\Classes\${APPKEY}.dcm\shell\open\command" "" '"$INSTDIR\${EXE}" --folder-of "%1"'
  WriteRegStr HKLM "Software\Classes\.dcm\OpenWithProgids" "${APPKEY}.dcm" ""
  WriteRegStr HKLM "Software\Classes\Applications\${EXE}\shell\open\command" "" '"$INSTDIR\${EXE}" --folder-of "%1"'
  WriteRegStr HKLM "Software\Classes\Applications\${EXE}\SupportedTypes" ".dcm" ""
  ; .newdicom is this program's own save format: open it directly on double-click
  WriteRegStr HKLM "Software\Classes\${APPKEY}.newdicom" "" "Dicomcraft-neurospine 저장본"
  WriteRegStr HKLM "Software\Classes\${APPKEY}.newdicom\DefaultIcon" "" "$INSTDIR\app.ico"
  WriteRegStr HKLM "Software\Classes\${APPKEY}.newdicom\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
  WriteRegStr HKLM "Software\Classes\.newdicom" "" "${APPKEY}.newdicom"
  WriteRegStr HKLM "Software\Classes\Applications\${EXE}\SupportedTypes" ".newdicom" ""
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section "탐색기 오른쪽 클릭 메뉴 'Dicomcraft-neurospine으로 열기'" SecMenu
  ; Folder: reads every DICOM file inside (sub-folders too).
  WriteRegStr HKLM "Software\Classes\Directory\shell\${APPKEY}" "" "Dicomcraft-neurospine으로 열기"
  WriteRegStr HKLM "Software\Classes\Directory\shell\${APPKEY}" "Icon" "$INSTDIR\app.ico"
  WriteRegStr HKLM "Software\Classes\Directory\shell\${APPKEY}" "MultiSelectModel" "Player"
  WriteRegStr HKLM "Software\Classes\Directory\shell\${APPKEY}\command" "" '"$INSTDIR\${EXE}" "%1"'
  ; Empty space inside an open folder: that folder.
  WriteRegStr HKLM "Software\Classes\Directory\Background\shell\${APPKEY}" "" "이 폴더를 Dicomcraft-neurospine으로 열기"
  WriteRegStr HKLM "Software\Classes\Directory\Background\shell\${APPKEY}" "Icon" "$INSTDIR\app.ico"
  WriteRegStr HKLM "Software\Classes\Directory\Background\shell\${APPKEY}\command" "" '"$INSTDIR\${EXE}" "%V"'
  ; Any file (DICOM files often have no extension): the file plus every DICOM file beside it.
  WriteRegStr HKLM "Software\Classes\*\shell\${APPKEY}" "" "Dicomcraft-neurospine으로 열기 (폴더 전체)"
  WriteRegStr HKLM "Software\Classes\*\shell\${APPKEY}" "Icon" "$INSTDIR\app.ico"
  WriteRegStr HKLM "Software\Classes\*\shell\${APPKEY}" "MultiSelectModel" "Player"
  WriteRegStr HKLM "Software\Classes\*\shell\${APPKEY}\command" "" '"$INSTDIR\${EXE}" --folder-of "%1"'
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

LangString DESC_MAIN 1042 "뷰어 본체 (필수). 분석 모듈(컬러 맵·정량 패널, 연구용)이 들어 있으며 보기 메뉴에서 끌 수 있습니다."
LangString DESC_BASIC 1042 "분석 모듈을 아예 빼고 만든 기본 뷰어를 함께 설치합니다 (일반 PACS 뷰어 기능만)."
LangString DESC_DESKTOP 1042 "바탕 화면에 바로 가기를 만듭니다."
LangString DESC_MENU 1042 "탐색기에서 폴더나 DICOM 파일을 오른쪽 클릭 > [Dicomcraft-neurospine으로 열기]로 그 폴더의 영상을 모두 읽습니다. 여러 개를 고르거나 다시 열면 이미 열린 창에 함께 모입니다."
LangString DESC_ASSOC 1042 "탐색기에서 .dcm 파일을 오른쪽 클릭 > 연결 프로그램에 이 뷰어가 나오게 합니다. 기존 기본 프로그램은 바꾸지 않습니다."
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} $(DESC_MAIN)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecBasic} $(DESC_BASIC)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} $(DESC_DESKTOP)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAssoc} $(DESC_ASSOC)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMenu} $(DESC_MENU)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
  SetShellVarContext all
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\${EXE_BASIC}"
  Delete "$INSTDIR\app.ico"
  Delete "$INSTDIR\README-ko.txt"
  Delete "$INSTDIR\notice-ko.txt"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME}.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME} 기본판.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\사용 안내.lnk"
  Delete "$SMPROGRAMS\${APPNAME}\${APPNAME} 제거.lnk"
  RMDir "$SMPROGRAMS\${APPNAME}"
  Delete "$DESKTOP\${APPNAME}.lnk"

  DeleteRegValue HKLM "Software\Classes\.dcm\OpenWithProgids" "${APPKEY}.dcm"
  DeleteRegKey HKLM "Software\Classes\${APPKEY}.dcm"
  DeleteRegKey HKLM "Software\Classes\${APPKEY}.newdicom"
  DeleteRegValue HKLM "Software\Classes\.newdicom" ""
  DeleteRegKey HKLM "Software\Classes\Applications\${EXE}"
  DeleteRegKey HKLM "Software\Classes\Directory\shell\${APPKEY}"
  DeleteRegKey HKLM "Software\Classes\Directory\Background\shell\${APPKEY}"
  DeleteRegKey HKLM "Software\Classes\*\shell\${APPKEY}"
  DeleteRegKey HKLM "${UNINST_KEY}"
  DeleteRegKey HKLM "Software\${APPKEY}"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  ; The access log and settings in %LOCALAPPDATA%\DicomViewer are kept on purpose (audit trail).
SectionEnd
