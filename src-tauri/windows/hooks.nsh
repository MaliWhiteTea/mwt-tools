; adb keeps a server running in the background. While it runs, Windows does not
; let adb.exe be replaced or deleted, so stop it before updating or uninstalling.
!macro STOP_ADB
  ${If} ${FileExists} "$INSTDIR\adb.exe"
    nsExec::Exec '"$INSTDIR\adb.exe" kill-server'
    Pop $R9
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro STOP_ADB
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro STOP_ADB
!macroend
