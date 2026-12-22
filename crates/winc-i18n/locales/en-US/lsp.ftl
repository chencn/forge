## Status bar. Items read “name · state”; the name is “Language server” until a server is found.

lsp-idle = Language server · Not started
lsp-idle-name = { $server } · Not started
lsp-status-searching = Language server · Searching…
lsp-status-missing = Language server · Not found
lsp-unavailable-short = Language server · Unavailable
lsp-ready-more = { $server } +{ $count }
lsp-starting = { $server } · Starting…
lsp-stopping = { $server } · Stopping…
lsp-progress = { $server } · Working…
lsp-progress-percent = { $server } · { $percent }%
lsp-failed = { $server } · Could not start
lsp-elsewhere-short = { $server } · Another window

## Status item tooltips and search results.

lsp-searching = Finding a language server…
lsp-missing = Language server not found
lsp-project-selection-unknown = The project selected “{ $server }” in lsp.select, but it isn’t an available server for { $language }; using the default server instead
lsp-large-file = Language servers don’t support large files
lsp-unavailable = Language servers can’t be used with this document
lsp-ready = { $server } · { $errors ->
    [one] { $errors } error
   *[other] { $errors } errors
}, { $warnings ->
    [one] { $warnings } warning
   *[other] { $warnings } warnings
}
lsp-progress-title = { $server } · { $title }
lsp-progress-title-percent = { $server } · { $title } · { $percent }%
lsp-elsewhere = Language server features for this file are provided in another window
lsp-origin-project = Using the language server from { $project }

## Status bar menu and problem list.

lsp-menu = Language Server
lsp-log = Show Server Log
lsp-log-name = “{ $server }” Log
lsp-problems = Show Problems
lsp-no-problems = No problems reported by language servers
lsp-problem-line = Line { $line }
lsp-problems-hidden = { $count ->
    [one] { $count } more problem not listed
   *[other] { $count } more problems not listed
}
lsp-revoke = Disable Language Server for This Project
lsp-silence = Don’t Ask for This Project

## Enable prompt.

lsp-offer = Enable “{ $server }” for “{ $project }”?
lsp-offer-project-options = This project sets server options. Language servers may run code from this project.
lsp-offer-trust = Language servers may run code from this project
lsp-enable = Enable

## Server start failures and exits.

lsp-exited = The language server exited
lsp-command-empty = The language server command is empty
lsp-command-relative = The language server command must be an absolute path or a program name
lsp-command-invalid = Invalid language server command: { $error }
lsp-command-not-found = No executable at “{ $command }” on this machine
lsp-host-unavailable = Cannot query the language server’s host
lsp-install-window-unavailable = Open an editor window on the selected host and try installing again.
lsp-start-failed = Could not start “{ $server }”
lsp-fell-back = “{ $from }” could not start: { $reason }. “{ $to }” is available instead
lsp-typescript-no-tsserver = TypeScript 7 no longer includes the tsserver.js that “typescript-language-server” needs. Install typescript 7 in the project or globally to use its own language server (“tsc --lsp --stdio”), or install typescript 5.x or 6.x
lsp-vue-typescript-missing = Vue script features need “typescript-language-server”; install it first
lsp-vue-typescript-7 = Vue script features need “typescript-language-server” with typescript 5.x or 6.x. TypeScript 7’s language server can’t load the Vue plugin
lsp-vue-plugin-missing = Couldn’t find “@vue/typescript-plugin”; reinstall “@vue/language-server”

## Command status on the settings page.

lsp-cannot-run = Cannot run
lsp-command-missing = Command not found
lsp-server-detail = { $path } · { $detail }

## Formatting, code actions, and renaming.

lsp-format-failed = The language server could not format this text
lsp-no-actions = No code actions available at this position
lsp-quick-fix = Quick Fix
lsp-diagnostic-copied = Copied the diagnostic
lsp-actions-refactor = Refactor
lsp-actions-other = Other
lsp-rename-hint = { common-key-enter } Rename · Esc Cancel
lsp-renaming = Renaming…
lsp-rename-unavailable = The language server can’t rename the symbol at this position
lsp-edit-failed = Could not apply the edits from the language server

lsp-missing-local = Not found on this machine’s login PATH · { $servers }
lsp-missing-wsl = Not found in WSL distribution “{ $distro }” · { $servers }
lsp-missing-ssh = Not found on SSH host “{ $host }” · { $servers }
lsp-status-crashed = { $server } · Stopped
lsp-crashed = “{ $server }” stopped unexpectedly
lsp-launch-error = Check the executable path and permission to run it.
lsp-timeout-command = Server timed out. Run “{ $command }” in a terminal to check for a toolchain or version mismatch.
lsp-timeout = Server timed out. Run the server’s version command in a terminal to check for a toolchain or version mismatch.
lsp-invalid-capabilities = Invalid server capabilities. Try updating the server.
lsp-protocol-error = Invalid language server response. Try updating the server.
lsp-rejected = The server rejected the request. Check its settings and log.
lsp-transport-error = Lost communication with the server. Check the log.
lsp-exited-early = The server stopped before it was ready.
lsp-exit-code = Exit code { $code }
lsp-show-log = Show Log
lsp-retry = Restart

## Language server installation.

lsp-install = Install
lsp-install-server = Install { $server }
lsp-install-enable-terminal = Enable Terminal and install { $server }
lsp-install-requires = Requires { $tool } to run “{ $command }”
lsp-install-typescript-guide = For TypeScript 7, select “tsc --lsp --stdio”. For the legacy server, use TypeScript 5 or 6 in the project, then run “{ $command }”.
lsp-install-path = The installer finished, but Winc could not find “{ $server }”. Check that its directory is on PATH.
lsp-install-with-terminal = Enable Terminal and install

# 上游新增（同步合入，功能未启用前休眠）
lsp-problems-title = Problems
