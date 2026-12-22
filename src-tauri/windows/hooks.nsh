; Locruss installer hooks (included by Tauri's NSIS installer; see tauri.conf.json → bundle.windows.nsis).
;
; When Locruss is uninstalled, ask whether to also delete the user's data (chats, models, settings).
; - Never during updates (/UPDATE): updates must keep everything.
; - Silent/passive uninstalls keep the data, unless /DELETEAPPDATA is given.
; - Ticking the uninstaller's "Delete the application data" box also means "delete everything".
; The deleting itself is done by Locruss (locruss.exe --remove-data), which only touches a folder marked
; as Locruss's (".locruss"), only deletes what Locruss created, and never follows folder links
; (e.g. a models folder shared with another app), at any depth.
; This runs before the program files are removed, while locruss.exe still exists.

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ; The data can't be deleted while Locruss (and its engine) is running.
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"

    ClearErrors
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --data-status' $R8
    ${IfNot} ${Errors}
    ${AndIf} $R8 == 0
      StrCpy $R7 0
      ${If} $DeleteAppDataCheckboxState = 1
        StrCpy $R7 1
      ${ElseIf} $PassiveMode <> 1
        ${If} ${Cmd} `MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Do you also want to delete your Locruss data?$\r$\n$\r$\nThis includes all your chats, downloaded AI models and settings.$\r$\n$\r$\nIf you are reinstalling or upgrading Locruss, choose No.$\r$\n$\r$\nYes: delete everything (cannot be undone).$\r$\nNo: keep it, so Locruss finds your chats and models again next time." /SD IDNO IDYES`
          StrCpy $R7 1
        ${EndIf}
      ${EndIf}

      ${If} $R7 = 1
        ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --remove-data' $R8
        ${If} $R8 != 0
          MessageBox MB_OK|MB_ICONEXCLAMATION "Some Locruss data could not be deleted. You can remove the LocrussData folder by hand." /SD IDOK
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

; Arriving as an update from Lychnos (the app's earlier name): the installer creates no shortcuts
; during an update, because an update normally already has them. Locruss is a new program name and
; has none, so they are made here: a Start menu one, and a desktop one if Lychnos had one.
; Only while Lychnos is still installed, so a shortcut the user removed later is not brought back.
!macro NSIS_HOOK_POSTINSTALL
  ${If} $UpdateMode = 1
    ; (Lychnos's uninstaller leaves its registry entry behind, so the program file is what counts.)
    ReadRegStr $R6 HKCU "Software\lychnos\Lychnos" ""
    ${If} $R6 == ""
      StrCpy $R6 "$LOCALAPPDATA\Lychnos"
    ${EndIf}
    ${If} ${FileExists} "$R6\lychnos.exe"
      ${IfNot} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
        CreateShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
        !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\${PRODUCTNAME}.lnk"
      ${EndIf}
      ${If} ${FileExists} "$DESKTOP\Lychnos.lnk"
      ${AndIfNot} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
        CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
        !insertmacro SetLnkAppUserModelId "$DESKTOP\${PRODUCTNAME}.lnk"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ; After an update Windows can go on showing the old icon on shortcuts: it is told that icons
  ; may have changed (SHCNE_ASSOCCHANGED), which makes it read them again.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend
