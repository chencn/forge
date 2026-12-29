## 狀態列。狀態項寫作「名稱 · 狀態」，尚未確定伺服器時名稱為「語言伺服器」。

lsp-idle = 語言伺服器 · 未啟動
lsp-idle-name = { $server } · 未啟動
lsp-status-searching = 語言伺服器 · 正在查詢…
lsp-status-missing = 語言伺服器 · 未找到
lsp-unavailable-short = 語言伺服器 · 不可用
lsp-ready-more = { $server } +{ $count }
lsp-starting = { $server } · 正在啟動…
lsp-stopping = { $server } · 正在停止…
lsp-progress = { $server } · 正在處理…
lsp-progress-percent = { $server } · { $percent }%
lsp-failed = { $server } · 無法啟動
lsp-elsewhere-short = { $server } · 另一個視窗

## 狀態項的懸停提示和查詢結果。

lsp-searching = 正在查詢語言伺服器…
lsp-missing = 未找到語言伺服器
lsp-project-selection-unknown = 專案在 lsp.select 中選擇了「{ $server }」，但 { $language } 的可選伺服器中沒有它，已改用預設伺服器
lsp-large-file = 語言伺服器不支援大檔案
lsp-unavailable = 此文件無法使用語言伺服器
lsp-ready = { $server } · { $errors } 個錯誤、{ $warnings } 個警告
lsp-progress-title = { $server } · { $title }
lsp-progress-title-percent = { $server } · { $title } · { $percent }%
lsp-elsewhere = 此檔案在另一個視窗中由語言伺服器提供功能
lsp-origin-project = 使用「{ $project }」的語言伺服器

## 狀態列選單和問題列表。

lsp-menu = 語言伺服器
lsp-log = 檢視伺服器日誌
lsp-log-name = 「{ $server }」日誌
lsp-problems = 檢視問題
lsp-no-problems = 暫無語言伺服器報告的問題
lsp-problem-line = 第 { $line } 行
lsp-problems-hidden = 另有 { $count } 個問題未列出
lsp-revoke = 停用此專案的語言伺服器
lsp-silence = 不再為此專案詢問

## 啟用提示。

lsp-offer = 要為「{ $project }」啟用「{ $server }」嗎？
lsp-offer-project-options = 此專案指定了伺服器選項。語言伺服器可能執行專案中的程式碼。
lsp-offer-trust = 語言伺服器可能執行此專案中的程式碼
lsp-enable = 啟用

## 伺服器啟動失敗與結束。

lsp-exited = 語言伺服器已結束
lsp-command-empty = 語言伺服器命令為空
lsp-command-relative = 語言伺服器命令須為絕對路徑或程式名
lsp-command-invalid = 語言伺服器命令無效：{ $error }
lsp-command-not-found = 在本機路徑「{ $command }」下未找到可執行檔案
lsp-host-unavailable = 無法查詢語言伺服器所在的主機
lsp-install-window-unavailable = 請在所選主機上開啟編輯視窗，再重試安裝。
lsp-start-failed = 無法啟動「{ $server }」
lsp-fell-back = 「{ $from }」無法啟動：{ $reason }。可改用「{ $to }」
lsp-typescript-no-tsserver = TypeScript 7 不再提供「typescript-language-server」所需的 tsserver.js。請在專案中或全域性安裝 typescript 7 以使用它自帶的語言伺服器（「tsc --lsp --stdio」），或安裝 5.x 或 6.x 版本的 typescript
lsp-vue-typescript-missing = Vue 的指令碼功能需要「typescript-language-server」，請先安裝
lsp-vue-typescript-7 = Vue 的指令碼功能需要「typescript-language-server」與 5.x 或 6.x 版本的 typescript，TypeScript 7 的語言伺服器無法載入 Vue 外掛
lsp-vue-plugin-missing = 未找到「@vue/typescript-plugin」，請重新安裝「@vue/language-server」

## 設定頁中的命令狀態。

lsp-cannot-run = 無法執行
lsp-command-missing = 未找到此命令
lsp-server-detail = { $path } · { $detail }

## 格式化、程式碼操作和重新命名。

lsp-format-failed = 語言伺服器無法格式化此文字
lsp-no-actions = 此位置無可用的程式碼操作
lsp-quick-fix = 快速修復
lsp-diagnostic-copied = 已複製診斷資訊
lsp-actions-refactor = 重構
lsp-actions-other = 其他
lsp-rename-hint = { common-key-enter } 重新命名 · Esc 取消
lsp-renaming = 正在重新命名…
lsp-rename-unavailable = 語言伺服器無法重新命名此位置的符號
lsp-edit-failed = 無法套用語言伺服器傳回的修改

lsp-missing-local = 在本機登入環境的 PATH 中未找到 { $servers }
lsp-missing-wsl = 在 WSL 發行版「{ $distro }」中未找到 { $servers }
lsp-missing-ssh = 在 SSH 主機「{ $host }」上未找到 { $servers }
lsp-status-crashed = { $server } · 已停止
lsp-crashed = 「{ $server }」意外結束
lsp-launch-error = 請檢查程式路徑是否正確，以及是否有執行許可權。
lsp-timeout-command = 伺服器回應逾時。請在終端機執行「{ $command }」，檢查工具鏈或版本是否匹配。
lsp-timeout = 伺服器回應逾時。請在終端機執行伺服器的版本查詢命令，檢查工具鏈或版本是否匹配。
lsp-invalid-capabilities = 伺服器傳回的能力宣告無效，請嘗試更新伺服器。
lsp-protocol-error = 伺服器傳回的訊息不符合協定，請嘗試更新伺服器。
lsp-rejected = 伺服器拒絕了請求，請檢查伺服器設定和日誌。
lsp-transport-error = 與伺服器的通訊中斷，請檢視日誌。
lsp-exited-early = 伺服器在就緒前已結束。
lsp-exit-code = 結束代碼 { $code }
lsp-show-log = 檢視日誌
lsp-retry = 重新啟動

## 安裝語言伺服器

lsp-install = 安裝
lsp-install-server = 安裝 { $server }
lsp-install-enable-terminal = 啟用終端機並安裝 { $server }
lsp-install-requires = 請先安裝 { $tool }，再執行「{ $command }」
lsp-install-typescript-guide = TypeScript 7 請選擇「tsc --lsp --stdio」。如要使用舊版伺服器，請在專案中使用 TypeScript 5 或 6，再執行「{ $command }」。
lsp-install-path = 安裝命令已執行完畢，但 Forge 未找到「{ $server }」。請檢查其所在目錄是否已加入 PATH。
lsp-install-with-terminal = 啟用終端機並安裝

# 上游新增鍵的繁體譯文（同步合入，功能未啟用前休眠）
lsp-problems-title = 問題
