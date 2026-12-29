## 菜单栏与程序坞菜单

menu-edit = 编辑
menu-emoji-symbols = 表情与符号
menu-settings = 设置…
menu-about = 关于 { $name }
menu-services = 服务
menu-hide = 隐藏 { $name }
menu-hide-others = 隐藏其他
menu-show-all = 全部显示
menu-quit = 退出 { $name }
menu-file = 文件
menu-find = 查找
menu-view = 视图
menu-help = 帮助
menu-install-command = 安装 winc 命令…
menu-release-notes = 更新日志
menu-check-updates = 检查更新
menu-window = 窗口
menu-window-enter-full-screen = 进入全屏幕
menu-window-minimize = 最小化
menu-window-zoom = 缩放
menu-window-bring-all-to-front = 前置全部窗口

## 状态栏菜单

menu-reopen-with-encoding = 通过编码重新打开
menu-save-with-encoding = 通过编码保存
menu-indent-size = 缩进大小
menu-tab-size = 制表符长度

## 编辑区与文件菜单

menu-table = 表格
menu-image-size = 图片大小
menu-image-original-size = 原始大小
menu-paste-plain = 粘贴为纯文本
menu-open-image = 在新标签中打开图片
menu-open-with = 打开方式
menu-open-with-pdf = Forge PDF 预览
menu-open-with-image = Forge 图片预览
menu-open-with-default = 选择 { $pattern } 的默认打开方式
plugin-view-fallback = 首选插件不可用，将用 Forge 打开此文件。
menu-open-with-text = 文本编辑器
menu-copy-image = 复制图片
menu-copy-link-text = 复制链接文字
menu-copy-link-url = 复制链接地址
menu-open-recent-in-new-window = 在新窗口中打开「{ $name }」
menu-copied-path = 已复制路径
menu-copied-relative-path = 已复制相对路径
menu-copied-file-name = 已复制文件名
menu-copy-as-prompt = 复制为提示词
menu-copied-as-prompt = 已复制为提示词
menu-copied-as-prompt-skipped = 已复制为提示词，跳过 { $count } 个文件
menu-copy-as-prompt-empty = 没有可复制为提示词且未超过大小上限的文本文件
menu-copy-as-prompt-list-failed = 无法列出所选目录中的文件
menu-copy-as-prompt-too-many = 一次最多复制 { $limit } 个文件，请减少所选文件
menu-copied-reference = 已复制 { $reference }
menu-copy-reference-unsaved = 文件尚未保存，无路径可复制

## 格式化工具菜单

menu-tool-auto-format-desc = 优先使用项目配置的工具，其次使用已安装的工具
menu-tool-auto-fix-desc = 仅使用项目配置的修复工具
menu-tool-not-installed = { $name }（未安装）
menu-tool-status-unknown = { $name }（安装状态未知）

## 日志中的提交菜单

menu-log-checkout-branch = 签出「{ $branch }」
menu-log-new-worktree-branch = 在新工作树中签出「{ $branch }」
menu-log-cherry-pick-onto = 拣选到「{ $branch }」
menu-log-reset-branch = 将「{ $branch }」重置到此提交
menu-log-reset-soft-desc = 更改全部保留在暂存区
menu-log-reset-mixed-desc = 更改保留在工作区，不暂存
menu-log-reset-hard-desc = 丢弃所有未提交的更改

## 分支菜单

menu-git-current-branch = 当前分支
menu-git-switch-to-worktree = 切换到工作树「{ $name }」
menu-git-checkout-stale-worktree = 所在工作树的目录已不存在，请先清理失效的工作树
menu-git-finish-operation = 完成{ $operation }…
menu-git-continue-operation = 继续{ $operation }
menu-git-abort-operation = 中止{ $operation }
menu-git-continue-desc = 请先在文件中解决冲突，再标记为已解决
menu-git-abort-desc = 恢复到操作开始前的状态
menu-git-skip = 跳过此提交
menu-git-skip-desc = 丢弃此提交的更改，继续处理其后的提交
menu-git-push-ahead = { $count } 个提交 → { $target }
menu-git-push-up-to-date = 到 { $target }，无待推送的提交
menu-git-push-set-upstream = 推送「{ $branch }」并设为上游
menu-git-push-publish-to = 推送「{ $branch }」到 { $target }
menu-git-pull-behind = { $count } 个提交 ← { $upstream }
menu-git-pull-from = 从 { $upstream }
menu-git-pull-no-upstream = 当前分支未设置上游
menu-git-fetch-desc = 下载远程更新，不修改本地分支

## 右键菜单项

menu-new-file = 新建文件…
menu-new-folder = 新建目录…
menu-remove-folder = 从项目中移除
menu-rename-group = 重命名项目…
menu-open-group = 打开项目
menu-save-project = 保存项目…
menu-close-project = 关闭项目
menu-open-in-new-window = 在新窗口中打开
menu-open-in-terminal = 在终端中打开
menu-run-in-terminal = 在终端中运行
menu-close-tabs-right = 关闭右侧标签页
menu-close-tabs-left = 关闭左侧标签页
menu-close-saved-tabs = 关闭已保存的标签页
menu-compare-selected = 比较所选文件
menu-compare = 比较
menu-compare-with-clipboard = 与剪贴板比较
menu-compare-selection-with-clipboard = 所选内容与剪贴板比较
menu-compare-with-saved = 与已保存的版本比较
menu-compare-with-branch = 与分支比较…
menu-compare-with-previous = 与上一版本比较
menu-compare-with-tab = 与「{ $name }」比较
menu-compare-with-active-tab = 与当前标签比较
menu-compare-with-other-tab = 与其他标签比较
menu-download = 下载…
menu-reveal-in-tree = 在文件树中显示
menu-tree-collapse-all = 折叠所有目录
menu-tree-locate = 定位当前文件
menu-tree-filter = 按名称筛选
menu-tree-sort-order = 排序方式
menu-reveal-source = 在源代码中显示
menu-filter-no-match = 无匹配项
menu-text-width = 正文宽度
menu-markdown-line-numbers = 显示行号
menu-add-bookmark = 添加书签
menu-remove-bookmark = 移除书签
menu-detect-language = 按文件名识别
menu-search-dismiss = 从结果中移除
menu-terminal-clear = 清除终端
menu-terminal-maximize = 最大化面板
menu-terminal-move-right = 移到右侧新分栏
menu-terminal-move-down = 移到下方新分栏
menu-terminal-move-to-right-panel = 移到右侧面板
menu-terminal-move-to-bottom-panel = 移到底部
menu-terminal-close = 关闭终端
menu-terminal-copy-command = 复制命令
menu-terminal-copy-output = 复制输出
menu-terminal-rerun = 重新运行

## 表格菜单

menu-table-insert-row-above = 在上方插入行
menu-table-insert-row-below = 在下方插入行
menu-table-insert-column-left = 在左侧插入列
menu-table-insert-column-right = 在右侧插入列
menu-table-align-left = 左对齐
menu-table-align-center = 居中
menu-table-align-right = 右对齐

## Git 菜单项

menu-new-worktree = 新建工作树…
menu-git = Git
menu-git-fetch = 获取
menu-git-pull = 拉取
menu-git-push = 推送
menu-git-continue = 继续
menu-git-show-diff = 显示差异
menu-git-open-file = 打开文件
menu-git-pull-rebase = 拉取并变基
menu-git-pull-merge = 拉取并合并
menu-git-pull-mode = { $detail } · { $mode }
menu-git-pull-mode-merge = 合并
menu-git-pull-mode-rebase = 变基
menu-log-tag = 标签「{ $name }」
menu-log-branch = 分支「{ $name }」
menu-log-branches = 分支
menu-log-tags = 标签
menu-log-copy = 复制
menu-log-edit-history = 编辑历史
menu-log-navigate = 转到
menu-log-show-refs = 查看全部引用…
menu-git-add = 添加到 Git
menu-git-commit-file = 提交文件…
menu-git-roll-back = 回滚
menu-git-stash-files = 储藏…
menu-git-ignore = 加入 .gitignore
menu-git-exclude = 加入 .git/info/exclude
menu-git-ignore-file = 此文件
menu-git-ignore-directory = 此目录
menu-git-ignore-extension = 此扩展名的全部文件
menu-git-ignore-folder = 所在的目录
menu-git-roll-back-change = 回滚此处更改
menu-git-file-history = 显示文件历史
menu-git-blame = 逐行追溯
menu-git-stash = 储藏更改…
menu-log-checkout = 签出提交
menu-log-new-worktree = 在新工作树中签出此提交
menu-log-cherry-pick = 拣选到当前分支
menu-log-revert = 还原提交
menu-log-reset-soft = 软重置
menu-log-reset-mixed = 混合重置
menu-log-reset-hard = 硬重置…
menu-log-new-branch = 新建分支…
menu-log-new-tag = 新建标签…
menu-log-interactive-rebase = 从此处交互式变基…
menu-log-reword = 编辑提交说明…
menu-log-fixup = 修正到此提交…
menu-log-squash-into = 压缩到此提交…
menu-log-squash-commits = 压缩提交…
menu-log-squash-count = 压缩 { $count } 个提交…
menu-log-compare-commits = 比较这两个提交
menu-log-drop-commit = 删除提交…
menu-log-drop-count = 删除 { $count } 个提交…
menu-log-undo-commit = 撤销提交…
menu-log-push-up-to = 推送此前所有提交…
menu-log-go-to-child = 转到子提交
menu-log-go-to-parent = 转到父提交
menu-log-copy-oid = 复制提交号
menu-log-copy-short-oid = 复制短提交号
menu-log-copy-patch = 复制为补丁
menu-log-compare-with-local = 与本地版本比较
menu-log-copy-message = 复制提交说明
menu-log-compare-worktree = 与本地工作区比较
menu-log-compare-revision = 与指定版本比较…
menu-log-go-to = 转到提交号、分支或标签…
menu-log-show-in-log = 在日志中显示
menu-log-all-branches = 全部分支
menu-log-all-dates = 全部日期
menu-log-all-paths = 全部路径
menu-log-other-path = 其他路径…
menu-log-last-day = 最近 24 小时
menu-log-last-days = 最近 { $count } 天
menu-log-last-year = 最近一年
menu-log-author-me = 我
menu-log-column-refs = 独立分支列
menu-log-column-author = 作者
menu-log-column-date = 日期
menu-log-column-hash = 提交号
menu-log-all-authors = 全部作者
menu-commit-check = 勾选
menu-commit-uncheck = 取消勾选
menu-git-stage = 暂存
menu-git-unstage = 取消暂存
menu-commit-list = 以列表显示
menu-commit-change-list = 变更列表
menu-commit-sort-path = 按路径排序
menu-commit-sort-name = 按名称排序
menu-commit-sort-status = 按状态排序
menu-commit-view = 显示与排序
menu-commit-discard-all = 放弃所有更改…
menu-commit-discard-checked = 放弃已勾选的更改…
menu-commit-check-all = 全部勾选
menu-commit-uncheck-all = 全部取消勾选
menu-commit-commits = 提交
menu-commit-changes = 更改
menu-git-tags = 标签
menu-commit-tree = 以树形显示
menu-commit-staging-area = 暂存区布局
menu-git-branches = 分支
menu-git-worktrees = 工作树
menu-git-repositories = 仓库
menu-commit-all-repositories = 显示全部仓库
menu-git-show-output = 显示 Git 输出
menu-commit-expand-all = 全部展开
menu-commit-collapse-all = 全部折叠
menu-commit-undo = 撤销提交
menu-commit-and-push = 提交并推送
menu-commit-and-sync = 提交并同步
menu-commit-amend = 修改上次提交
menu-commit-sign-off = 签署（Signed-off-by）
menu-commit-checks = 提交检查
menu-commit-reformat = 格式化代码
menu-commit-check-todo = 检查 TODO
menu-commit-recent-messages = 最近的提交信息
menu-commit-co-author = 添加共同作者
menu-commit-no-verify = 本次提交跳过钩子
menu-set-read-only = 设为只读
menu-clear-read-only = 取消只读
menu-set-read-only-all = 全部设为只读
menu-clear-read-only-all = 全部取消只读
menu-shortcut-change = 更改快捷键…
menu-edit-theme = 编辑主题
menu-delete-theme = 删除主题…
menu-shortcut-add = 添加快捷键…
menu-shortcut-remove = 移除快捷键
menu-shortcuts-reset-all = 恢复全部默认快捷键
menu-shortcut-reset = 恢复默认

menu-hex-copy-text = 按文字复制
menu-hex-go-to = 转到偏移…

menu-clear-recent = 清空最近列表…
menu-remove-from-recent = 从最近列表中移除
menu-recent-rename = 重命名…
menu-pin-tab = 固定标签页
menu-unpin-tab = 取消固定标签页
menu-recent-pin = 置顶
menu-recent-unpin = 取消置顶

menu-customize-snippet = 自定义此片段
menu-customize-snippet-project = 自定义到项目
## 块把手菜单

menu-md-block-copy = 复制
menu-md-block-cut = 剪切
menu-md-block-paste = 粘贴
menu-md-block-delete = 删除
menu-md-block-move-up = 上移
menu-md-block-move-down = 下移
menu-md-block-insert-above = 在上方插入块
menu-md-block-insert-below = 在下方插入块
menu-md-block-paragraph = 正文
menu-md-block-callout = 转换为提示块
menu-md-block-callout-note = 说明
menu-md-block-callout-tip = 技巧
menu-md-block-callout-important = 重要
menu-md-block-callout-warning = 警告
menu-md-block-callout-caution = 注意

# 上游新增（同步合入，功能未启用前休眠）
menu-copy-markdown = 复制为 Markdown
menu-search-language = 搜索语言…
menu-log-restore-file = 恢复此版本
