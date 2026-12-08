; Installer hook: remove the previous Forge install before this one lands.
;
; The previous installer registered its uninstall entry under the product name
; and installed into a different directory, so without this the machine ends up
; with two copies of Forge. Runs only while installing; uninstalling is unchanged.
!macro customInit
  ReadRegStr $0 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Forge" "UninstallString"
  StrCmp $0 "" forge_old_install_done
  DetailPrint "Removing the previous Forge installation..."
  ClearErrors
  ExecWait '"$0" /S'
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Forge"
  forge_old_install_done:
!macroend
