## Panel

terminal-dock-bottom = Dock to bottom
terminal-dock-right = Dock to right
terminal-tabs-top = Tabs at top
terminal-tabs-right = Tabs on right
terminal-maximize-panel = Maximize panel
terminal-restore-panel = Restore panel
terminal-move-to-editor = Move terminal to editor area
terminal-move-to-panel = Move terminal to panel
terminal-tab-default-name = Terminal
terminal-new = New Terminal
terminal-more = More Actions
terminal-switch = Switch Terminal
terminal-module-disabled = The terminal module isn’t enabled

## Terminal helper

terminal-helper-missing = Couldn’t find the terminal helper; reinstall Forge
terminal-helper-start-failed = Couldn’t start the terminal helper: { $error }
terminal-start-not-found = Couldn’t find the program “{ $program }”
terminal-start-failed = Couldn’t start “{ $program }”: { $error }
terminal-needs-conpty = The terminal needs Windows 10 version 1809 or later
terminal-helper-exited = The terminal helper exited
terminal-helper-version-mismatch = The terminal helper’s version doesn’t match Forge; reinstall Forge
terminal-process-exited = Process exited (exit code { $code })
terminal-disconnected = Terminal connection lost
terminal-preparing = Preparing the terminal on { $host }…
terminal-restart = Restart
terminal-restart-confirm = Restart this terminal?
terminal-restart-confirm-detail = The connection to this terminal was lost. Restarting ends any programs still running in it.
terminal-restart-confirm-action = Restart

## Commands and output

terminal-command-fallback = Command
terminal-quoted-command = “{ $command }”
terminal-command-failed = { $name } failed with exit code { $code } ({ $duration })
terminal-command-finished = { $name } finished ({ $duration })
terminal-command-copied = Command copied
terminal-output-restored = Output from the previous session
terminal-no-failed-commands = No failed commands
terminal-run-failed-diagnostic = Command failed: { $command }
terminal-no-error-location = No file locations found in the last failed command’s output
terminal-error-position = Error { $index }/{ $total }: { common-key-enter } Open
terminal-folded-lines-unit = { $count ->
        [one] line
       *[other] lines
    }
terminal-selection-copied = Selection copied
terminal-link-open-failed = Couldn’t open link: { $error }
terminal-port-forwarded = Port { $remote } on { $host } is forwarded to local port { $local }
terminal-port-forward-failed = Couldn’t forward port { $remote } on { $host }: { $error }
terminal-port-not-listening = Nothing is listening on port { $remote } on { $host }
terminal-notification = { $title }: { $body }
terminal-status-permission = Needs approval
terminal-status-question = Needs an answer
terminal-status-auth = Needs sign-in
terminal-status-blocked = Needs attention
terminal-status-error = Failed

## Find

terminal-find-placeholder = Find in terminal
terminal-find-searching = Searching…
terminal-find-no-results = No results

## Close confirmation

terminal-quit-confirm-one = Quit and end “{ $name }”?
terminal-quit-confirm-many = { $count ->
        [one] Quit and end { $count } running program?
       *[other] Quit and end { $count } running programs?
    }
terminal-quit-confirm-detail = Programs are still running in the terminal. Quitting Forge will end them.
terminal-close-window-confirm-one = Close the window and end “{ $name }”?
terminal-close-window-confirm-many = { $count ->
        [one] Close the window and end { $count } running program?
       *[other] Close the window and end { $count } running programs?
    }
terminal-close-window-confirm-detail = Programs are still running in this window’s terminal. Closing the window will end them.
terminal-switch-folder-confirm-one = Open another folder and end “{ $name }”?
terminal-switch-folder-confirm-many = { $count ->
        [one] Open another folder and end { $count } running program?
       *[other] Open another folder and end { $count } running programs?
    }
terminal-switch-folder-confirm-detail = Programs are still running in the terminal. Opening another folder in this window closes the current folder’s terminals and ends them.
terminal-switch-folder-confirm-button = Open
terminal-close-folder-confirm-one = Close the folder and end “{ $name }”?
terminal-close-folder-confirm-many = { $count ->
        [one] Close the folder and end { $count } running program?
       *[other] Close the folder and end { $count } running programs?
    }
terminal-close-folder-confirm-detail = Programs are still running in the terminal. Closing the folder will end them.
terminal-close-confirm = End “{ $name }”?
terminal-close-confirm-detail = Closing this terminal tab will end the program running in it.
terminal-paste-confirm = { $count ->
        [one] Paste { $count } line into the terminal?
       *[other] Paste { $count } lines into the terminal?
    }
terminal-paste-confirm-detail = The program in the terminal hasn’t enabled bracketed paste, so each line will run as a separate command right away.
terminal-upload-started = Sending the clipboard to { $host }…
terminal-upload-failed = Couldn’t send the clipboard to the remote host: { $error }
terminal-upload-folder = Folders can’t be pasted into a remote terminal: { $name }
terminal-upload-too-large = { $size } is too large to send to the remote host ({ $limit } at most)
terminal-upload-no-image = Couldn’t read the image on the clipboard
terminal-upload-no-folder = Couldn’t create a folder for it on the remote host
terminal-upload-elsewhere = Sent to the remote host: { $path }
terminal-image-paste-failed = Couldn’t paste the clipboard image: { $error }
terminal-image-saved-elsewhere = Saved the clipboard image to { $path }

## 运行配置。

terminal-shell-select = Select Shell
terminal-run-select = Select Run Configuration
terminal-run-again = Run Again
terminal-run-confirm = Run “{ $name }”?
terminal-run-confirm-detail = This command comes from the project’s .winc/run.json and runs with your user permissions. Run it only if you trust this project.
terminal-run-confirm-detected = Forge generated this command from the project’s files, and it runs code from the project. Run it only if you trust this project.
terminal-run-confirm-command = Command: { $command }
terminal-run-confirm-cwd = Working directory: { $cwd }
terminal-run-confirm-env = Environment variable: { $variable }
terminal-run-confirm-action = Run
terminal-python-confirm = Load this project’s Python environment in terminals?
terminal-python-confirm-detail = The environment is at { $path }. Once loaded, its programs run ahead of system commands with the same name. Load it only if you trust this project.
terminal-python-confirm-action = Load
terminal-python-confirm-decline = Don’t Load
terminal-python-placeholder = Select a Python interpreter or enter its path…
terminal-python-count = { $count ->
    [one] 1 interpreter
   *[other] { $count } interpreters
}
terminal-python-none = No matching interpreters
terminal-python-auto = Automatic
terminal-python-auto-detail = The project’s virtual environment, uv or Poetry; otherwise the system interpreter
terminal-python-chosen = Python interpreter: { $name }
terminal-python-remote = Selecting a Python interpreter isn’t supported for remote folders
terminal-run-plugin-dropped = “{ $name }” didn’t start because its plugin changed.
terminal-run-create-failed = Couldn’t create run configurations: { $error }
terminal-run-add = Add Run Configuration
terminal-run-stopped = Stopped
terminal-run-finished = Completed
terminal-run-failed = “{ $name }” failed (exit code { $code })
terminal-run-file-unsupported = Couldn’t run “{ $name }” in the terminal: this kind of file isn’t supported
terminal-run-menu-running = Running · { $command }
terminal-run-menu-filter = Filter by name
terminal-run-foot-edit = Edit Configurations
terminal-run-foot-rescan = Detect again
terminal-split-group = { $count ->
    [one] { $count } terminal
   *[other] { $count } terminals
}
terminal-git-editor-new-only = Open terminals keep their previous git editor

# 上游新增（同步合入，功能未启用前休眠）
terminal-tab-remote = { $name } ({ $host })
