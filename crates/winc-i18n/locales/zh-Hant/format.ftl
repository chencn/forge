## 任務名稱。

format-task-format = 格式化
format-task-fix = 修復
format-cancelled = 已取消

## 設定中的格式化工具行。

format-tool-custom = 自定義
format-tool-from-project = 由專案設定（.winc/config.json）指定
format-tool-auto = 自動
format-tool-auto-reason = 自動 · 根據 { $reason }
format-tool-auto-installed = 自動 · 已安裝
format-tool-auto-with-reason = { $name }（{ $reason }）
format-tool-unset = 未設定
format-tool-off = 已停用
format-tool-off-project = 專案設定已停用
format-tool-off-detail = 此語言不執行{ $task ->
        [fix] 修復
       *[other] 格式化
    }工具，選擇一個工具即可重新啟用
format-tool-fix-unset = 專案未設定修復工具，請選擇要使用的工具
format-tool-no-auto = 不自動選擇工具，請選擇要使用的工具
format-tool-no-preset = 無預設的工具，請選擇「自定義命令…」
format-tool-searching = 正在查詢可用的工具…
format-tool-status-unknown = 安裝狀態未知
format-tool-not-installed = 未安裝
format-tool-not-installed-names = 未安裝 { $names }
format-tool-list-comma = { "、" }
format-tool-list-separator = { " 或 " }
format-tool-reads-disk = 該命令讀取磁碟上的檔案，不包含未儲存的修改
format-tool-not-found = 未找到「{ $tool }」
format-install-link = 安裝方法…
format-tool-custom-command = 自定義命令…
format-tool-remove = 移除
format-tool-disable = 停用

## 執行前的確認。

format-approval-on-save-what = 專案設定開啟的「儲存時{ $task ->
        [fix] 修復
       *[other] 格式化
    }」
format-approval-on-save-detail = 此專案的 .winc/config.json 要求每次儲存前先{ $task ->
        [fix] 修復
       *[other] 格式化
    }。{ $task ->
        [fix] 修復
       *[other] 格式化
    }工具將讀取並執行專案中的設定，請僅在信任此專案時允許。
format-approval-project-command = 專案設定中的{ $task ->
        [fix] 修復
       *[other] 格式化
    }命令
format-approval-project-command-detail = 命令來自 .winc/config.json：{ $command }
format-approval-project-tool = 專案中的「{ $tool }」
format-approval-project-tool-detail = { $path } 由此專案提供。請僅在信任此專案時執行。
format-approval-allow-question = 允許{ $what }嗎？
format-approval-run-question = 允許執行{ $what }嗎？
format-approval-allow = 允許
format-approval-run = 執行
format-approval-use-system = 使用系統中安裝的版本
format-approval-deny = 不允許
format-approval-declined = 已選擇不執行{ $what }
format-approval-needed = 需要先確認是否允許執行{ $what }

## 格式化的結果。

format-unsaved-no-language = 檔案尚未儲存，無法確定語言，請在狀態列中選擇語言
format-unsaved-reads-disk = 檔案尚未儲存，{ $language } 的{ $task ->
        [fix] 修復
       *[other] 格式化
    }命令需要讀取磁碟上的檔案
format-save-note = 使用 { $tool } { $task ->
        [fix] 修復
       *[other] 格式化
    }了 { $count } 行
format-save-step-failed = 未{ $task ->
        [fix] 修復
       *[other] 格式化
    }：{ $error }
format-saved-with-notes = 已儲存 { $name }，{ $notes }
format-note-separator = ，
format-clean = 格式正確，無需更改
format-clean-selection = 所選內容格式正確，無需更改
format-clean-named = 「{ $name }」格式正確，無需更改
format-fix-clean = 無需修復
format-fix-clean-named = 「{ $name }」無需修復
format-modified-during = 檔案在{ $task ->
        [fix] 修復
       *[other] 格式化
    }期間被修改，未套用結果
format-modified-during-named = 「{ $name }」在{ $task ->
        [fix] 修復
       *[other] 格式化
    }期間被修改，未套用結果
format-applied = 已使用 { $tool } { $task ->
        [fix] 修復
       *[other] 格式化
    }，更改了 { $count } 行
format-applied-selection = 已使用 { $tool } { $task ->
        [fix] 修復
       *[other] 格式化
    }所選內容，更改了 { $count } 行
format-applied-named = 已使用 { $tool } { $task ->
        [fix] 修復
       *[other] 格式化
    }「{ $name }」，更改了 { $count } 行
format-failed = 無法{ $task ->
        [fix] 修復
       *[other] 格式化
    }：{ $error }
format-failed-named = 無法{ $task ->
        [fix] 修復
       *[other] 格式化
    }「{ $name }」：{ $error }

## 執行工具時的錯誤。

format-unknown-language = 無法識別檔案的語言
format-no-fixer-configured = 專案未設定 { $language } 的修復工具（{ $names }），可在設定中指定
format-no-auto-tool = { $language } 無可自動使用的{ $task ->
        [fix] 修復
       *[other] 格式化
    }工具，請在設定中指定命令
format-tool-turned-off = 已在設定中停用 { $language } 的{ $task ->
        [fix] 修復
       *[other] 格式化
    }
format-command-empty = 命令為空
format-command-unclosed-single-quote = 命令中的單引號未閉合
format-command-unclosed-double-quote = 命令中的雙引號未閉合
format-no-formatter-installed = 未安裝 { $language } 格式化工具（{ $names }）
format-no-range = 「{ $tool }」不支援格式化所選內容
format-range-reads-file = 「{ $tool }」處理整個檔案，不支援格式化所選內容
format-preset-tool-not-found = 專案使用 { $preset }（{ $reason }），但未找到「{ $tool }」
format-no-permission = 「{ $tool }」無執行許可權
format-spawn-failed = 「{ $tool }」啟動失敗（{ $error }）
format-timeout = 「{ $tool }」超過 { $count } 秒未完成。新安裝的工具首次執行可能較慢，請重試
format-output-too-large = 「{ $tool }」的輸出超過 { $size } MB
format-exit-code = 結束代碼 { $code }
format-killed-by-signal = 被訊號終止
format-transcript-note = （工作目錄：檔案所在目錄，{ $status }）
format-tool-error = 「{ $tool }」執行失敗（結束代碼 { $code }）
format-tool-exited = 「{ $tool }」意外結束
format-no-output = 「{ $tool }」未傳回任何輸出
format-tool-edited-file = 「{ $tool }」直接修改了磁碟上的檔案，請把命令中的 { "{file}" } 改為 { "{temp-file}" }
format-temp-file-local-only = 「{ $tool }」的命令使用 { "{temp-file}" }，僅支援本機的檔案
format-temp-file-failed = 無法使用臨時檔案：{ $error }
format-output-not-utf8 = 「{ $tool }」的輸出不是 UTF-8 文字
format-eslint-unreadable = 無法讀取「{ $tool }」的結果
format-eslint-parse-error = 無法解析
format-eslint-fatal = { $message }（{ $line }:{ $column }）
format-error-position = （{ $line }:{ $column }）
format-file-too-large = 檔案過大
format-json-syntax-error = JSON 語法錯誤（第 { $line } 行，第 { $column } 列）
format-json-depth-limit = JSON 巢狀層數過深
format-json-builtin = 內建 JSON

## 安裝說明。

format-install-title = 安裝格式化工具
format-install-not-found-one = 未找到「{ $tool }」。
format-install-not-found-many = 未找到格式化工具。安裝以下任一工具後，Forge 將使用第一個已安裝的工具：{ $tools }。
format-install-quoted = 「{ $name }」
format-install-list-separator = 、
format-install-intro =
    Forge 不內建格式化和修復工具，使用系統或專案中已安裝的工具。
    安裝後重試，無需重啟 Forge。
format-install-run-any = 在終端機中執行以下任一命令（需先安裝對應的包管理器）：
format-install-run-here = 在終端機中執行（本機可用）：
format-install-other = 其他方式：
format-install-docs = 文件：{ $url }
format-install-project-declared = 專案的 package.json 已宣告此依賴，安裝專案依賴即可：
format-install-add-to-project = 新增為專案的開發依賴（與團隊使用同一版本）：
format-install-note-rustfmt = rustfmt 隨 Rust 工具鏈提供；缺失時可使用 rustup 單獨安裝。
format-install-note-gofmt = gofmt 隨 Go 提供。
format-install-note-eslint = ESLint 通常安裝在專案中；此命令將安裝 ESLint 並建立設定檔。
format-install-note-clang-format = macOS 上的 Xcode 和命令列開發者工具已包含 clang-format。
format-install-note-swift-format = Xcode 16 及以上版本和命令列開發者工具已包含 swift-format。
format-install-note-xmllint = macOS 已預裝 xmllint。
