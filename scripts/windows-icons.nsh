; 覆盖安装会沿用原 EXE 路径。仅通知资源管理器重新读取本应用的图标，
; 不清空系统图标缓存，也不恢复用户主动删除的快捷方式或改变固定项。
!macro PortShuntRefreshIcon path
  IfFileExists "${path}" 0 +3
    Push "${path}"
    System::Call 'shell32::SHChangeNotify(i 0x2000, i 0x0005, ws, p 0)'
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro PortShuntRefreshIcon "$INSTDIR\${MAINBINARYNAME}.exe"
  !insertmacro PortShuntRefreshIcon "$DESKTOP\${PRODUCTNAME}.lnk"
  !insertmacro PortShuntRefreshIcon "$SMPROGRAMS\${PRODUCTNAME}.lnk"
!macroend
