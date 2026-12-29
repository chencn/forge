## 多個領域共用的文案：通用按鈕和選項。

common-button-mnemonic = { $title }({ $key })
common-cancel = 取消
common-dont-ask = 不再詢問
common-open = 開啟
common-save = 儲存
common-save-as-label = 儲存為：
common-list-separator = 、
common-open-with-default-app = 用預設應用開啟
common-reveal-in-finder = 在Finder中顯示
common-reveal-in-folder = { $platform ->
    [windows] 在檔案總管中顯示
   *[other] 在目錄中顯示
}
common-key-enter = { $platform ->
    [macos] ↩
   *[other] Enter
}
common-close = 關閉
common-close-dialog-first = 請先關閉目前對話方塊

## 移到垃圾桶

common-trash = { $platform ->
    [macos] 垃圾桶
   *[other] 資源回收筒
}
common-trash-confirm-folder = 要將目錄「{ $name }」及其內容移到{ common-trash }嗎？
common-trash-confirm-item = 要將「{ $name }」移到{ common-trash }嗎？
common-trash-confirm-items = 要將這 { $count } 項移到{ common-trash }嗎？
common-trash-confirm-detail = 可從{ common-trash }中恢復。
common-trash-move = 移到{ common-trash }
common-trash-moved-item = 已移到{ common-trash }：{ $name }
common-trash-moved-items = 已將 { $count } 項移到{ common-trash }
common-delete-confirm-folder = 要永久刪除目錄「{ $name }」及其內容嗎？
common-delete-confirm-item = 要永久刪除「{ $name }」嗎？
common-delete-confirm-items = 要永久刪除這 { $count } 項嗎？
common-delete-confirm-detail = 不經過{ common-trash }，刪除後無法恢復。
common-delete-button = 永久刪除
common-deleted-item = 已刪除：{ $name }
common-deleted-items = 已刪除 { $count } 項
common-trash-delete-failed = 無法刪除「{ $name }」：{ $error }
common-trash-invalid-path = 路徑無效
common-trash-no-file-manager = 系統檔案管理服務不可用
common-trash-failed = 無法移到{ common-trash }
common-trash-failed-code = 無法移到{ common-trash }（錯誤程式碼 { $code }）
common-trash-cancelled = 已取消，未移到{ common-trash }
common-trash-unsupported = 此平臺不支援移到資源回收筒

## 開啟連結（終端機、Markdown 預覽）
common-link-scheme-not-allowed = 僅支援 http、https 和 mailto 連結

## 新建工作樹、新建分支對話方塊

common-dialog-new-worktree = 新建工作樹
common-dialog-new-branch = 新建分支
common-dialog-branch = 分支
common-dialog-name = 名稱
common-dialog-base = 基於
common-dialog-location = 位置
common-dialog-worktree-placeholder = 新分支名稱或現有分支
common-dialog-branch-placeholder = 新分支名稱
common-dialog-branch-name = 分支名稱
common-dialog-copy-ignored = 複製被忽略的檔案
common-dialog-open-in-new-window = 在新視窗中開啟
common-dialog-checkout-after-create = 建立後簽出
common-dialog-track-remote = 跟蹤所選遠端分支
common-dialog-upstream-hint = 上游：{$upstream}
common-dialog-no-upstream-hint = 不設定上游
common-dialog-creating = 正在建立…

## 移到「應用程式」資料夾

app-move-title = 要將 Forge 移到「應用程式」資料夾嗎？
app-move-detail = Forge 目前在「{ $folder }」中直接執行，無法自動更新。移到「應用程式」資料夾後，原件將移到垃圾桶，系統中只保留這一份 Forge。
app-move-detail-image = Forge 目前從磁碟映像執行，無法自動更新。移到「應用程式」資料夾後，磁碟映像將被推出，系統中只保留這一份 Forge。
app-move-button = 移到「應用程式」資料夾
app-move-stay = 不移動
app-move-failed = 無法移到「應用程式」資料夾：{ $error }
app-move-target-running = 「應用程式」資料夾中的 Forge 正在執行，請先將其結束
app-move-trash-failed = 無法將「{ $path }」移到垃圾桶
app-move-copy-failed = 複製失敗（{ $status }）
app-move-relaunch-failed = 無法重新啟動 Forge：{ $error }
app-move-unknown-location = 無法確定 Forge 的位置
close-confirm-quit = 要結束嗎？
close-confirm-window = 要關閉此視窗嗎？
net-proxy = 連不上代理伺服器
net-proxy-auth = 代理伺服器要求認證
net-certificate = 無法驗證伺服器的證書
net-timeout = 連線逾時
net-network = 連不上伺服器
net-server = 伺服器傳回了錯誤
net-rate-limited = 請求過於頻繁，請稍後再試
net-invalid = 收到的內容無效

# 上游新增鍵的繁體譯文（同步合入，功能未啟用前休眠）
common-dialog-error-title = 錯誤詳情
common-dialog-error-details = 詳情
common-dialog-copy-error = 複製錯誤資訊
