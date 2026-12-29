## 面板

terminal-dock-bottom = 停靠到底部
terminal-dock-right = 停靠到右侧
terminal-tabs-top = 标签在顶部
terminal-tabs-right = 标签在右侧
terminal-maximize-panel = 最大化面板
terminal-restore-panel = 还原面板
terminal-move-to-editor = 将终端移到编辑区
terminal-move-to-panel = 将终端移到面板
terminal-tab-default-name = 终端
terminal-new = 新建终端
terminal-more = 更多操作
terminal-switch = 切换终端
terminal-module-disabled = 终端模块未启用

## 终端组件

terminal-helper-missing = 未找到终端组件，请重新安装 Forge
terminal-helper-start-failed = 无法启动终端组件：{ $error }
terminal-start-not-found = 未找到程序「{ $program }」
terminal-start-failed = 无法启动「{ $program }」：{ $error }
terminal-needs-conpty = 终端需要 Windows 10 1809 或更高版本
terminal-helper-exited = 终端组件已退出
terminal-helper-version-mismatch = 终端组件的版本与 Forge 不一致，请重新安装 Forge
terminal-process-exited = 进程已退出（退出码 { $code }）
terminal-disconnected = 终端连接已断开
terminal-preparing = 正在准备 { $host } 上的终端…
terminal-restart = 重新启动
terminal-restart-confirm = 要重新启动此终端吗？
terminal-restart-confirm-detail = 此终端的连接已断开，重新启动将结束其中仍在运行的程序。
terminal-restart-confirm-action = 重新启动

## 命令和输出

terminal-command-fallback = 命令
terminal-quoted-command = 「{ $command }」
terminal-command-failed = { $name }失败，退出码 { $code }（{ $duration }）
terminal-command-finished = { $name }已完成（{ $duration }）
terminal-command-copied = 已复制命令
terminal-output-restored = 以上是上次的输出
terminal-no-failed-commands = 无失败的命令
terminal-run-failed-diagnostic = 命令运行失败：{ $command }
terminal-no-error-location = 最后一条失败命令的输出中未找到文件位置
terminal-error-position = 错误 { $index }/{ $total }：{ common-key-enter } 打开
terminal-folded-lines-unit = { $count ->
       *[other] 行
    }
terminal-selection-copied = 已复制所选内容
terminal-link-open-failed = 无法打开链接：{ $error }
terminal-port-forwarded = { $host } 的端口 { $remote } 已转发到本机的 { $local }
terminal-port-forward-failed = 无法转发 { $host } 的端口 { $remote }：{ $error }
terminal-port-not-listening = { $host } 的端口 { $remote } 上没有程序在监听
terminal-notification = { $title }：{ $body }
terminal-status-permission = 需要批准
terminal-status-question = 需要回答
terminal-status-auth = 需要登录
terminal-status-blocked = 需要处理
terminal-status-error = 出错了

## 查找

terminal-find-placeholder = 在终端中查找
terminal-find-searching = 正在查找…
terminal-find-no-results = 无结果

## 关闭确认

terminal-quit-confirm-one = 要退出并结束「{ $name }」吗？
terminal-quit-confirm-many = 要退出并结束 { $count } 个正在运行的程序吗？
terminal-quit-confirm-detail = 终端中仍有程序在运行，退出 Forge 将结束这些程序。
terminal-close-window-confirm-one = 要关闭窗口并结束「{ $name }」吗？
terminal-close-window-confirm-many = 要关闭窗口并结束 { $count } 个正在运行的程序吗？
terminal-close-window-confirm-detail = 此窗口的终端中仍有程序在运行，关闭窗口将结束这些程序。
terminal-switch-folder-confirm-one = 要打开另一个目录并结束「{ $name }」吗？
terminal-switch-folder-confirm-many = 要打开另一个目录并结束 { $count } 个正在运行的程序吗？
terminal-switch-folder-confirm-detail = 终端中仍有程序在运行。在此窗口中打开其他目录将关闭当前目录的终端，并结束这些程序。
terminal-switch-folder-confirm-button = 打开
terminal-close-folder-confirm-one = 要关闭目录并结束「{ $name }」吗？
terminal-close-folder-confirm-many = 要关闭目录并结束 { $count } 个正在运行的程序吗？
terminal-close-folder-confirm-detail = 终端中仍有程序在运行，关闭目录将结束这些程序。
terminal-close-confirm = 要结束「{ $name }」吗？
terminal-close-confirm-detail = 关闭此终端标签页将结束其中正在运行的程序。
terminal-paste-confirm = 要将 { $count } 行文字粘贴到终端吗？
terminal-paste-confirm-detail = 终端中的程序未开启括号粘贴，每一行将作为单独的命令立即执行。
terminal-upload-started = 正在把剪贴板中的内容传到 { $host }…
terminal-upload-failed = 无法把剪贴板中的内容传到远端主机：{ $error }
terminal-upload-folder = 不能把文件夹粘贴到远端终端：{ $name }
terminal-upload-too-large = { $size } 太大，没有传到远端主机（每次最多 { $limit }）
terminal-upload-no-image = 剪贴板中的图片无法读取
terminal-upload-no-folder = 无法在远端主机上创建存放目录
terminal-upload-elsewhere = 已传到远端主机：{ $path }
terminal-image-paste-failed = 无法粘贴剪贴板中的图片：{ $error }
terminal-image-saved-elsewhere = 剪贴板中的图片已存为：{ $path }

## 运行配置。

terminal-shell-select = 选择 Shell
terminal-run-select = 选择运行配置
terminal-run-again = 重新运行
terminal-run-confirm = 要运行「{ $name }」吗？
terminal-run-confirm-detail = 此命令来自项目的 .winc/run.json，将以当前用户的权限执行。请仅在信任此项目时运行。
terminal-run-confirm-detected = 此命令由 Forge 根据项目文件生成，将执行项目中的代码。请仅在信任此项目时运行。
terminal-run-confirm-command = 命令：{ $command }
terminal-run-confirm-cwd = 工作目录：{ $cwd }
terminal-run-confirm-env = 环境变量：{ $variable }
terminal-run-confirm-action = 运行
terminal-python-confirm = 要为终端加载此项目的 Python 环境吗？
terminal-python-confirm-detail = 环境位于 { $path }。加载后，其中的程序会先于系统中的同名命令运行。请仅在信任此项目时加载。
terminal-python-confirm-action = 加载
terminal-python-confirm-decline = 不加载
terminal-python-placeholder = 选择 Python 解释器，或输入解释器的路径…
terminal-python-count = { $count } 个解释器
terminal-python-none = 无匹配的解释器
terminal-python-auto = 自动选择
terminal-python-auto-detail = 项目的虚拟环境、uv 或 Poetry，否则为系统的解释器
terminal-python-chosen = Python 解释器：{ $name }
terminal-python-remote = 远端的目录不支持选择 Python 解释器
terminal-run-plugin-dropped = 插件已变化，「{ $name }」未运行。
terminal-run-create-failed = 无法创建运行配置：{ $error }
terminal-run-add = 添加运行配置
terminal-run-stopped = 已停止
terminal-run-finished = 已完成
terminal-run-failed = 「{ $name }」运行失败（退出码 { $code }）
terminal-run-file-unsupported = 无法在终端中运行「{ $name }」：不支持此类文件
terminal-run-menu-running = 运行中 · { $command }
terminal-run-menu-filter = 按名称筛选
# Forge 运行配置下拉底部动作条那两条（`run.editConfigs` / `run.rescan`）。
terminal-run-foot-edit = 编辑程序配置
terminal-run-foot-rescan = 重新识别
terminal-split-group = { $count } 个终端
terminal-git-editor-new-only = 已打开的终端仍使用原来的 git 编辑器

# 上游新增（同步合入，功能未启用前休眠）
terminal-tab-remote = { $name } ({ $host })
