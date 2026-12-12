; Muse installer hook: stamp the AppUserModelID on the Start Menu shortcut on
; every install.
;
; The bundled template writes System.AppUserModel.ID when it creates the
; shortcut, but it skips that step on an update or a silent install and never
; repairs a shortcut an older version left behind. Windows then has no app
; identity for com.samer.musewrapper, refuses every toast and reports nothing.
; The hook runs after install with $INSTDIR and $SMPROGRAMS in scope, and the
; template's own SetLnkAppUserModelId macro is already included.

!macro NSIS_HOOK_POSTINSTALL
  ${If} ${FileExists} "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
    !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
  ${ElseIf} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  ${EndIf}
!macroend
