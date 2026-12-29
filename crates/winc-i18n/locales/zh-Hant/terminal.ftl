## 面板

terminal-dock-bottom = 停靠到底部
terminal-dock-right = 停靠到右側
terminal-maximize-panel = 最大化面板
terminal-restore-panel = 還原面板
terminal-move-to-editor = 將終端機移到編輯區
terminal-move-to-panel = 將終端機移到面板
terminal-tab-default-name = 終端機
terminal-new = 新建終端機
terminal-module-disabled = 終端機模組未啟用

## 終端機元件

terminal-helper-missing = 未找到終端機元件，請重新安裝 Forge
terminal-helper-start-failed = 無法啟動終端機元件：{ $error }
terminal-start-not-found = 未找到程式「{ $program }」
terminal-start-failed = 無法啟動「{ $program }」：{ $error }
terminal-needs-conpty = 終端機需要 Windows 10 1809 或更高版本
terminal-helper-exited = 終端機元件已結束
terminal-helper-version-mismatch = 終端機元件的版本與 Forge 不一致，請重新安裝 Forge
terminal-process-exited = 處理程序已結束（結束代碼 { $code }）
terminal-disconnected = 終端機連線已斷開
terminal-preparing = 正在準備 { $host } 上的終端機…
terminal-restart = 重新啟動
terminal-restart-confirm = 要重新啟動此終端機嗎？
terminal-restart-confirm-detail = 此終端機的連線已斷開，重新啟動將結束其中仍在執行的程式。
terminal-restart-confirm-action = 重新啟動

## 命令和輸出

terminal-command-fallback = 命令
terminal-quoted-command = 「{ $command }」
terminal-command-failed = { $name }失敗，結束代碼 { $code }（{ $duration }）
terminal-command-finished = { $name }已完成（{ $duration }）
terminal-command-copied = 已複製命令
terminal-output-restored = 以上是上次的輸出
terminal-no-failed-commands = 無失敗的命令
terminal-run-failed-diagnostic = 命令執行失敗：{ $command }
terminal-no-error-location = 最後一條失敗命令的輸出中未找到檔案位置
terminal-error-position = 錯誤 { $index }/{ $total }：{ common-key-enter } 開啟
terminal-folded-lines-unit = { $count ->
       *[other] 行
    }
terminal-selection-copied = 已複製所選內容
terminal-link-open-failed = 無法開啟連結：{ $error }
terminal-port-forwarded = { $host } 的埠 { $remote } 已轉發到本機的 { $local }
terminal-port-forward-failed = 無法轉發 { $host } 的埠 { $remote }：{ $error }
terminal-port-not-listening = { $host } 的埠 { $remote } 上沒有程式在監聽
terminal-notification = { $title }：{ $body }
terminal-status-permission = 需要批准
terminal-status-question = 需要回答
terminal-status-auth = 需要登入
terminal-status-blocked = 需要處理
terminal-status-error = 出錯了

## 查詢

terminal-find-placeholder = 在終端機中查詢
terminal-find-searching = 正在查詢…
terminal-find-no-results = 無結果

## 關閉確認

terminal-quit-confirm-one = 要結束並終止「{ $name }」嗎？
terminal-quit-confirm-many = 要結束並終止 { $count } 個正在執行的程式嗎？
terminal-quit-confirm-detail = 終端機中仍有程式在執行，結束 Forge 將結束這些程式。
terminal-close-window-confirm-one = 要關閉視窗並結束「{ $name }」嗎？
terminal-close-window-confirm-many = 要關閉視窗並結束 { $count } 個正在執行的程式嗎？
terminal-close-window-confirm-detail = 此視窗的終端機中仍有程式在執行，關閉視窗將結束這些程式。
terminal-switch-folder-confirm-one = 要開啟另一個目錄並結束「{ $name }」嗎？
terminal-switch-folder-confirm-many = 要開啟另一個目錄並結束 { $count } 個正在執行的程式嗎？
terminal-switch-folder-confirm-detail = 終端機中仍有程式在執行。在此視窗中開啟其他目錄將關閉目前目錄的終端機，並結束這些程式。
terminal-switch-folder-confirm-button = 開啟
terminal-close-folder-confirm-one = 要關閉目錄並結束「{ $name }」嗎？
terminal-close-folder-confirm-many = 要關閉目錄並結束 { $count } 個正在執行的程式嗎？
terminal-close-folder-confirm-detail = 終端機中仍有程式在執行，關閉目錄將結束這些程式。
terminal-close-confirm = 要結束「{ $name }」嗎？
terminal-close-confirm-detail = 關閉此終端機分頁將結束其中正在執行的程式。
terminal-paste-confirm = 要將 { $count } 行文字貼上到終端機嗎？
terminal-paste-confirm-detail = 終端機中的程式未開啟括號貼上，每一行將作為單獨的命令立即執行。
terminal-upload-started = 正在把剪貼簿中的內容傳到 { $host }…
terminal-upload-failed = 無法把剪貼簿中的內容傳到遠端主機：{ $error }
terminal-upload-folder = 不能把資料夾貼上到遠端終端機：{ $name }
terminal-upload-too-large = { $size } 太大，沒有傳到遠端主機（每次最多 { $limit }）
terminal-upload-no-image = 剪貼簿中的圖片無法讀取
terminal-upload-no-folder = 無法在遠端主機上建立存放目錄
terminal-upload-elsewhere = 已傳到遠端主機：{ $path }
terminal-image-paste-failed = 無法貼上剪貼簿中的圖片：{ $error }
terminal-image-saved-elsewhere = 剪貼簿中的圖片已存為：{ $path }

## 執行設定。

terminal-shell-select = 選擇 Shell
terminal-run-select = 選擇執行設定
terminal-run-again = 重新執行
terminal-run-confirm = 要執行「{ $name }」嗎？
terminal-run-confirm-detail = 此命令來自專案的 .winc/run.json，將以目前使用者的許可權執行。請僅在信任此專案時執行。
terminal-run-confirm-detected = 此命令由 Forge 根據專案檔案生成，將執行專案中的程式碼。請僅在信任此專案時執行。
terminal-run-confirm-command = 命令：{ $command }
terminal-run-confirm-cwd = 工作目錄：{ $cwd }
terminal-run-confirm-env = 環境變數：{ $variable }
terminal-run-confirm-action = 執行
terminal-python-confirm = 要為終端機載入此專案的 Python 環境嗎？
terminal-python-confirm-detail = 環境位於 { $path }。載入後，其中的程式會先於系統中的同名命令執行。請僅在信任此專案時載入。
terminal-python-confirm-action = 載入
terminal-python-confirm-decline = 不載入
terminal-python-placeholder = 選擇 Python 直譯器，或輸入直譯器的路徑…
terminal-python-count = { $count } 個直譯器
terminal-python-none = 無匹配的直譯器
terminal-python-auto = 自動選擇
terminal-python-auto-detail = 專案的虛擬環境、uv 或 Poetry，否則為系統的直譯器
terminal-python-chosen = Python 直譯器：{ $name }
terminal-python-remote = 遠端的目錄不支援選擇 Python 直譯器
terminal-run-plugin-dropped = 外掛已變化，「{ $name }」未執行。
terminal-run-create-failed = 無法建立執行設定：{ $error }
terminal-run-add = 新增執行設定
terminal-run-stopped = 已停止
terminal-run-finished = 已完成
terminal-run-failed = 「{ $name }」執行失敗（結束代碼 { $code }）
terminal-run-file-unsupported = 無法在終端機中執行「{ $name }」：不支援此類檔案
terminal-run-menu-running = 執行中 · { $command }
terminal-run-menu-filter = 按名稱篩選
terminal-run-foot-edit = 編輯程式設定
terminal-run-foot-rescan = 重新識別
terminal-split-group = { $count } 個終端機
terminal-git-editor-new-only = 已開啟的終端機仍使用原來的 git 編輯器

# 上游新增鍵的繁體譯文（同步合入，功能未啟用前休眠）
terminal-tab-remote = { $name } ({ $host })
