## Git command line: locating, running and reading output

git-unavailable-not-installed = Git not found. Install Git, or set the Git program in Settings
git-unavailable-not-found = The configured Git program “{ $program }” was not found. Check the Git program in Settings
git-unavailable-no-developer-tools = Command Line Developer Tools aren’t installed
git-version-too-old = Git { $version } is too old; some operations need { $minimum } or later
git-status-unreadable = Couldn’t read the output of git status
git-remote-head-missing = The repository did not report a default branch
git-status-truncated = Too many changed files in the repository; only the first { $count } are shown
git-push-no-remote = This repository has no remote configured
git-branch-no-upstream = “{ $name }” has no upstream branch
git-file-outside-repository = File isn’t in a Git repository
git-run-failed = Git failed
git-run-spawn-failed = Couldn’t run Git ({ $error })
git-trust-config-unreadable = Couldn’t read the repository’s configuration
git-trust-required = This repository runs programs automatically during Git operations ({ $commands }). Trust the repository first
git-list-separator = { ", " }
git-worktree-copy-invalid-glob = Invalid pattern “{ $glob }” in git.worktreeCopy: { $error }
git-worktree-copy-failed = Couldn’t copy “{ $path }”: { $error }

## Operations in progress

git-operation-merge = Merge
git-operation-rebase = Rebase
git-operation-cherry-pick = Cherry-Pick
git-operation-revert = Revert

## Resolving merge conflicts

git-conflict-accept-current = Accept Current
git-conflict-accept-incoming = Accept Incoming
git-conflict-accept-both = Accept Both

## Branch menu

git-branch-checkout = Check Out
git-branch-checkout-new-worktree = Check Out in New Worktree
git-branch-new-from = New Branch from This Branch…
git-branch-merge-into-current = Merge into Current Branch
git-branch-rebase-current-onto = Rebase Current Branch onto This Branch
git-branch-delete = Delete Branch
git-branch-delete-confirm = Delete branch “{ $name }”?
git-branch-delete-confirm-detail = Only the local branch is deleted. Remote branches aren’t affected.
git-branch-delete-confirm-button = Delete
git-branch-delete-also-remote = Also delete remote branch “{ $upstream }”
git-branch-delete-remote-confirm = Delete remote branch “{ $name }”?
git-branch-delete-remote-confirm-detail = Others using this remote won’t be able to fetch it anymore.
git-branch-delete-also-local = Also delete local branch “{ $name }”
git-branch-force-delete-confirm = Branch “{ $name }” isn’t fully merged. Delete it anyway?
git-branch-force-delete-confirm-detail = Commits that exist only on this branch may be lost.
git-branch-force-delete-confirm-button = Delete Anyway
git-branch-delete-remote-failed-after-local = Deleted local branch “{ $name }”, but couldn’t delete remote “{ $upstream }”: { $error }
git-branch-delete-local-failed-after-remote = Deleted remote branch “{ $remote }”, but couldn’t delete local “{ $name }”: { $error }
git-branch-delete-local-unmerged-after-remote = Deleted remote branch “{ $remote }”, but local “{ $name }” isn’t fully merged. Delete it from the local branch menu if you still want it gone.
git-branch-compare-with-current = Compare with Current Branch
git-open-in-browser = Open in Browser
git-copy-web-link = Copy Web Link
git-web-link-copied = Copied web link
git-web-link-failed = Couldn’t open the browser ({ $error })
git-history-group = Commit History
git-history-more = View Earlier Commits in Log
git-history-card-time = { $relative } ({ $absolute })
git-history-card-byline = { ", " }{ $time }
git-history-card-files = { $count ->
    [one] { $count } file
   *[other] { $count } files
}
git-history-card-added = +{ $count }
git-history-card-removed = −{ $count }
git-history-card-failed = Couldn’t read the changed files
git-stash-group = Stashes
git-peek-more-files = { $count ->
    [one] { $count } more file
   *[other] { $count } more files
}
git-stash-more = { $count ->
    [one] 1 more stash…
   *[other] { $count } more stashes…
}
git-stash-too-many = Too many files are selected to stash at once on Windows. Select whole folders, or stash in several parts.
git-peek-no-files = No changes to show
git-stash-apply = Apply
git-stash-pop = Pop
git-stash-drop = Drop
git-stash-drop-all = Drop All Stashes
git-stash-drop-all-confirm =
    { $count ->
        [one] Drop 1 stash?
       *[other] Drop { $count } stashes?
    }
git-stash-drop-all-confirm-detail = The changes in these stashes can’t be recovered after they’re dropped.
git-stash-drop-confirm = Drop stash “{ $name }”?
git-stash-gone = This stash no longer exists
git-stash-drop-confirm-detail = The changes in this stash can’t be recovered after it’s dropped.
git-stash-drop-confirm-button = Drop

## Background Git operations: what is running, and messages when it finishes

git-op-fetch = fetching
git-op-pull = pulling
git-op-push = pushing
git-op-pull-branch = pulling “{ $name }”
git-op-push-branch = pushing “{ $name }”
git-op-sync = syncing
git-op-stash = stashing changes
git-op-ignore = adding “{ $pattern }” to .gitignore
git-op-exclude = adding “{ $pattern }” to .git/info/exclude
git-ignore-tracked-folder = This folder contains tracked files and can’t be ignored as a whole
git-op-stash-apply = applying stash “{ $name }”
git-op-stash-pop = popping stash “{ $name }”
git-op-continue-merge = continuing the merge
git-op-continue-rebase = continuing the rebase
git-op-continue-cherry-pick = continuing the cherry-pick
git-op-continue-revert = continuing the revert
git-op-abort-merge = aborting the merge
git-op-abort-rebase = aborting the rebase
git-op-abort-cherry-pick = aborting the cherry-pick
git-op-abort-revert = aborting the revert
git-op-skip = skipping the commit
git-op-checkout = checking out “{ $name }”
git-op-merge = merging “{ $name }”
git-op-rebase-onto = rebasing onto “{ $name }”
git-op-delete-branch = deleting branch “{ $name }”
git-op-delete-remote-branch = deleting remote branch “{ $name }”
git-op-new-branch = creating branch “{ $name }”
git-op-new-tag = creating tag “{ $name }”
git-op-pull-rebase = pulling with rebase
git-op-pull-merge = pulling with merge
git-op-rename-branch = renaming branch “{ $name }”
git-op-init = initializing the repository
git-op-clone = cloning “{ $name }”
git-op-remote-add = adding remote “{ $name }”
git-op-remote-edit = updating remote “{ $name }”
git-op-remote-remove = removing remote “{ $name }”
git-op-tag-push = pushing tag “{ $name }”
git-op-tag-delete = deleting tag “{ $name }”
git-op-tag-delete-remote = deleting tag “{ $name }” from the remote
git-no-remote = No remote is configured
git-branch-favorite = Add to Favorites
git-branch-unfavorite = Remove from Favorites
git-branch-rename = Rename Branch…
git-branch-copy-name = Copy Branch Name
git-branch-copied = Copied branch name “{ $name }”
git-tag-new-branch = New Branch from This Tag…
git-tag-push = Push to Remote
git-tag-copy-name = Copy Tag Name
git-tag-copied = Copied tag name “{ $name }”
git-tag-delete = Delete Tag
git-tag-delete-remote = Delete from Remote
git-tag-delete-confirm = Delete tag “{ $name }”?
git-tag-delete-confirm-detail = Only the local tag is deleted. The remote tag isn’t affected.
git-tag-delete-remote-confirm = Delete tag “{ $name }” from the remote?
git-tag-delete-remote-confirm-detail = Collaborators can no longer fetch this tag from the remote. The local tag isn’t affected.
git-tag-delete-confirm-button = Delete
git-remotes-menu = Remotes
git-remote-add = Add Remote…
git-remote-edit = Change URL…
git-remote-remove = Remove
git-remote-add-title = Add Remote
git-remote-edit-title = Edit Remote
git-remote-name = Name
git-remote-url = URL
git-remote-url-placeholder = https://example.com/repo.git
git-remote-add-button = Add
git-remote-save-button = Save
git-remote-name-exists = A remote with this name already exists
git-remote-url-invalid = Invalid URL
git-remote-remove-confirm = Remove remote “{ $name }”?
git-remote-remove-confirm-detail = This remote’s configuration and remote-tracking branches are deleted. Content on the server isn’t affected.
git-remote-remove-confirm-button = Remove
git-clone-title = Clone Repository
git-clone-url = URL
git-clone-url-placeholder = https://example.com/repo.git or git@example.com:repo.git
git-clone-name-placeholder = From the URL
git-clone-button = Clone
git-clone-running = Cloning…
git-clone-progress = Cloning { $percent }%
git-clone-invalid-url = Invalid URL
git-clone-invalid-name = Invalid name
git-clone-no-parent = The selected location doesn’t exist
git-clone-occupied = The target folder already exists and isn’t empty
git-repository-add-title = Add Repository
git-repository-add-label = Location
git-repository-add-placeholder = A folder in the repository, absolute or relative to the open folder
git-repository-add-button = Add
git-repository-add-needs-folder = Open a folder with Git turned on first
git-repository-add-not-found = Couldn’t add repository: “{ $path }” isn’t in a Git repository
git-repository-added = Added repository “{ $name }”
git-repository-removed = Removed repository “{ $name }” from the list
git-op-canceled = Canceled { $what }
git-question-sign-in = Sign In to { $host }
git-question-unlock-key = Unlock SSH Key
git-question-host-key = Verify SSH Host
git-question-host-key-message = This is the first connection to this host. Verify the fingerprint before connecting.
git-question-input = Git Input Required
git-question-confirm = Git Confirmation Required
git-question-server = Server
git-question-origin = Asked by
git-question-account = Account
git-question-username = Username
git-question-password = Password
git-question-remember = Remember password
git-question-remember-passphrase = Remember passphrase
git-question-password-placeholder = Password or access token
git-question-key = Key
git-question-passphrase = Passphrase
git-question-host = Host
git-question-key-type = Key Type
git-question-fingerprint = Fingerprint
git-question-response = Response
git-question-sign-in-button = Sign In
git-question-unlock-button = Unlock
git-question-connect-button = Connect
git-question-ok-button = OK
git-output-title = Git Output
git-output-empty = No Git operations have run yet
git-output-exit-code = Exit code: { $code }
git-output-no-exit-code = No exit code
git-op-busy = Wait for the current Git operation to finish
git-op-done = Finished { $what }
git-op-done-summary = Finished { $what }: { $summary }
git-op-done-in = Finished { $what } in “{ $name }”
git-op-failed = Error { $what }: { $error }
git-op-failed-in = Error { $what } in “{ $name }”: { $error }

## Worktrees
git-worktree-group = Worktrees
git-worktree-more = { $count ->
    [one] 1 more worktree…
   *[other] { $count } more worktrees…
}
git-worktree-merged = Merged
git-worktree-detached = { $oid } (detached HEAD)
git-worktree-missing = Folder no longer exists
git-worktree-copied-ignored = { $count ->
    [one] Copied { $count } ignored file
   *[other] Copied { $count } ignored files
}
git-worktree-open-ask = Open worktree “{ $name }” in which window?
git-worktree-open-ask-detail = Opening it in this window closes the current tabs and terminals and replaces them with the worktree’s.
git-worktree-open-new-window = New Window
git-worktree-open-this-window = This Window
git-worktree-open-remember = Don’t ask again
git-worktree-open-elsewhere = Worktree “{ $name }” is open in another window
git-worktree-open-elsewhere-detail = Close that window first, then remove this worktree.
git-worktree-switch-to-window = Switch to Window
git-worktree-close-window-first = Close the window showing worktree “{ $name }” first, then remove the worktree
git-worktree-remove-confirm = Remove worktree “{ $name }”?
git-worktree-remove-confirm-detail = The worktree folder will be moved to the { common-trash }, where you can restore it.
git-worktree-remove-confirm-detail-remote = The worktree folder on the remote host will be deleted and can’t be restored.
git-worktree-remove-unreachable = { $count ->
    [one] { $count } commit on the detached HEAD doesn’t belong to any branch and can’t be recovered after removal. To keep it, create a branch for it in this worktree first.
   *[other] { $count } commits on the detached HEAD don’t belong to any branch and can’t be recovered after removal. To keep them, create a branch for them in this worktree first.
}
git-worktree-modified-files = { $count ->
    [one] { $count } modified file
   *[other] { $count } modified files
}
git-worktree-untracked-files = { $count ->
    [one] { $count } untracked file
   *[other] { $count } untracked files
}
git-worktree-files-separator = { " and " }
git-worktree-remove-uncommitted = This worktree has uncommitted changes: { $files }.
git-worktree-remove-button = Remove
git-worktree-remove-delete-branch = Also delete branch “{ $branch }”
git-worktree-close-dialog-first = Close the current dialog first, then remove the worktree
git-worktree-trash-failed = Couldn’t remove worktree “{ $name }”: { $error }
git-worktree-remove-record-failed = The folder was moved to the { common-trash }, but the worktree record couldn’t be removed from Git ({ $error }). Use “Prune Stale Worktrees” later
git-worktree-branch-deleted = Deleted branch “{ $branch }”
git-worktree-branch-delete-failed = The folder was moved to the { common-trash }, but branch “{ $branch }” couldn’t be deleted: { $error }
git-worktree-branch-delete-failed-remote = The folder on the remote host was deleted, but branch “{ $branch }” couldn’t be deleted: { $error }
git-op-checkout-new-worktree = checking out “{ $name }” in a new worktree
git-op-checkout-commit-new-worktree = checking out { $commit } in a new worktree
git-op-prune-worktrees = pruning stale worktrees
git-op-check-worktree = checking worktree “{ $name }”
git-op-remove-worktree = removing worktree “{ $name }”

## Log details pane

git-log-no-selection = Select a Commit
git-log-no-selection-detail = Select a commit on the left to see its message and changed files
git-log-details-commit = Commit
git-log-details-committed = committed { $time }
git-log-details-collapse = Show less
git-log-details-expand = Show { $count } more lines
git-log-details-parents = { $count ->
    [one] Parent
   *[other] Parents
}
git-log-details-children = { $count ->
    [one] Child
   *[other] Children
}
git-log-local-diff-title = { $name } · { $rev } ↔ Local
git-compare-branch-picker-placeholder = Search branches or tags to compare
git-compare-branch-missing = “{ $name }” does not exist on “{ $branch }”
git-compare-previous-missing = “{ $name }” has no previous version
git-compare-branch-identical = “{ $name }” matches “{ $branch }”
git-compare-branch-title = { $branch } ↔ { $name }
git-patch-merge = Git doesn’t create patches for merge commits
git-log-copied-patch = Copied the patch of commit { $commit }
git-log-file-restore-confirm = Restore “{ $name }” from { $rev }?
git-log-file-restore-confirm-detail = Any uncommitted changes to this file will be overwritten. This can’t be undone.
git-log-file-restore-confirm-button = Restore
git-log-patch-failed = Couldn’t create the patch: { $error }
git-log-details-branches = Branches
git-log-details-branches-loading = Looking…
git-log-details-branches-none = Not on any branch
git-log-details-branches-more = and { $count } more
git-log-details-loading-files = Loading changed files…
git-log-refs-title = Refs ({ $count })
git-log-refs-local = Local Branches
git-log-refs-remote = Remote Branches
git-log-refs-tags = Tags
git-log-refs-hint = Double-click to check out · Right-click for more
git-log-refresh = Refresh
git-log-locate-head = Go to HEAD
git-log-show-branches = Show Branches
git-log-hide-branches = Hide Branches
git-log-show-details = Show Commit Details
git-log-hide-details = Hide Commit Details
git-log-view-options = View Options
git-log-first-parent = First-Parent Only
git-log-expand-branches = Expand All Branches
git-log-collapse-branches = Collapse All Branches
git-compare-title = Compare Two Versions
git-compare-range-title = Changes of { $count } Selected Commits
git-log-path-title = Filter by Path
git-log-path-label = Path
git-log-path-placeholder = Relative to the repository root, e.g. src/app or *.rs
git-log-path-button = Filter
git-log-filter-date = Date
git-log-filter-path = Path
git-log-filter-branches = { $count } branches
git-log-filter-authors = { $count } authors
git-log-filter-paths = { $count } paths
git-go-to-title = Go to Hash, Branch or Tag
git-go-to-label = Target
git-go-to-placeholder = Hash, branch or tag, such as a1b2c3d or main
git-go-to-button = Go
git-go-to-invalid = Hashes, branch names and tag names contain no spaces and don’t start with “-”
git-go-to-unresolved = No matching commit, branch or tag
git-go-to-failed = Couldn’t go to “{ $revision }”: { $error }
git-compare-revision-title = Compare with Revision
git-compare-commit = Commit
git-compare-with = Compare with
git-compare-button = Compare
git-compare-failed = Couldn’t compare with “{ $revision }”: { $error }
git-compare-old = Old
git-compare-new = New
git-compare-no-differences = No differences between the two versions
git-compare-comparing = Comparing…
git-compare-branches-title = Compare Branches
git-compare-against = against
git-compare-forked = Since the fork at { $commit }
git-compare-branches-unchanged = No changes since the fork
git-compare-swap = Swap Sides
git-compare-no-fork = No fork point between the two branches was found
git-log-hint-select-file = Select File
git-log-hint-open-diff = Open Diff
git-log-hint-return = Back
git-log-hint-file-list = File List
git-log-hint-exit-compare = Exit Compare
git-log-hint-exit-multi = Exit Multi-Select
git-log-hint-click = Click
git-log-hint-view-commit = View Single Commit
git-log-hint-double-click = Double-Click
git-log-hint-cmd-click = { $key }-Click
git-log-hint-multi-select = Select Multiple
git-log-hint-go-back = Back

## Commit times

git-time-just-now = Just now
git-time-minutes-ago = { $count ->
    [one] { $count } minute ago
   *[other] { $count } minutes ago
}
git-time-today = Today { $time }
git-time-yesterday = Yesterday { $time }
git-time-date = { $month ->
    [1] Jan
    [2] Feb
    [3] Mar
    [4] Apr
    [5] May
    [6] Jun
    [7] Jul
    [8] Aug
    [9] Sep
    [10] Oct
    [11] Nov
   *[12] Dec
} { $day }
git-time-date-year = { $month ->
    [1] Jan
    [2] Feb
    [3] Mar
    [4] Apr
    [5] May
    [6] Jun
    [7] Jul
    [8] Aug
    [9] Sep
    [10] Oct
    [11] Nov
   *[12] Dec
} { $day }, { $year }

## Committing and rolling back

git-commit-message-required = Enter a commit message first
git-commit-unresolved-conflicts = { $count ->
    [one] { $count } file still has unresolved conflicts. Resolve them first
   *[other] { $count } files still have unresolved conflicts. Resolve them first
}
git-commit-nothing-checked = Select the files to commit first
git-commit-nothing-staged = Stage the files to commit first
git-commit-done = Committed { $oid }: { $subject }
git-commit-failed = Couldn’t commit: { $error }
git-commit-done-in = Committed { $oid } in “{ $name }”
git-commit-failed-in = Couldn’t commit in “{ $name }”: { $error }
git-commit-push-others = { $count ->
    [one] Also pushes 1 repository: { $names }
   *[other] Also pushes { $count } repositories: { $names }
}
git-push-others-failed = Pushed the current repository; other repositories failed: { $failed }
git-commit-not-pushed = Committed but not pushed: another Git operation was running
git-commit-not-pushed-in = Committed in “{ $name }” but not pushed: the repository was switched during the commit
git-commit-not-folded = Committed but not combined with the earlier commit: another Git operation was running
git-commit-partial = committed in { $done }; { $name }: { $error }
git-commit-others-left = Committed. { $count ->
    [one] 1 checked file in other repositories was
   *[other] { $count } checked files in other repositories were
} not committed: amending, or a merge or rebase in that repository, commits the current repository only
git-commit-hint-subject = Subject { $count }/{ $limit }
git-commit-hint-blank-line = Blank line after subject
git-generate = Generate Commit Message
git-generate-stop = Stop Generating
git-generate-off = Turn on “Generate Commit Messages” on the Git page of Settings first
git-generate-unset = Enter a model on the Git page of Settings first
git-generate-nothing = Select the changes to commit first
git-generate-failed = Couldn’t generate the commit message: { $error }
git-generate-empty = The model returned no commit message
git-commit-todo-confirm = { $count ->
    [one] The new content has 1 TODO or FIXME
   *[other] The new content has { $count } TODOs or FIXMEs
}
git-commit-todo-confirm-detail = Commit anyway?
git-commit-todo-confirm-button = Commit Anyway
git-commit-reformatted = { $count ->
    [one] Reformatted 1 file before committing
   *[other] Reformatted { $count } files before committing
}
git-commit-reformat-failed = { $count ->
    [one] Couldn’t reformat 1 file; committed it as is
   *[other] Couldn’t reformat { $count } files; committed them as is
}
git-commit-fixed = { $count ->
    [one] Fixed 1 file before committing
   *[other] Fixed { $count } files before committing
}
git-commit-fix-failed = { $count ->
    [one] Couldn’t fix 1 file; committed it as is
   *[other] Couldn’t fix { $count } files; committed them as is
}
git-commit-fixed-reformatted = { $count ->
    [one] Fixed and reformatted 1 file before committing
   *[other] Fixed and reformatted { $count } files before committing
}
git-commit-fix-reformat-failed = { $count ->
    [one] Couldn’t fix or reformat 1 file; committed it as is
   *[other] Couldn’t fix or reformat { $count } files; committed them as is
}
git-undo-commit-confirm = Undo the last commit?
git-undo-commit-confirm-detail = The changes in “{ $subject }” stay staged, and its message returns to the commit box.
git-undo-commit-confirm-button = Undo Commit
git-force-push-confirm = Force push “{ $branch }”?
git-force-push-confirm-detail = { $count ->
    [one] 1 upstream commit will be replaced with your rewritten local version. If others have pushed new commits since, the push is rejected.
   *[other] { $count } upstream commits will be replaced with your rewritten local versions. If others have pushed new commits since, the push is rejected.
}
git-force-push-confirm-button = Force Push
git-push-confirm-publish-button = Publish
git-push-confirm-review = Review Commits
git-push-confirm-more = { $count ->
    [one] and 1 more commit
   *[other] and { $count } more commits
}
git-push-confirm-push-button = Push
git-push-confirm-sync = Sync with { $upstream }?
git-push-confirm-sync-detail = { $ahead ->
    [one] Pulls { $behind } and pushes { $ahead } commit with { $target }.
   *[other] Pulls { $behind } and pushes { $ahead } commits with { $target }.
}
git-push-confirm-sync-detail-to = { $behind ->
    [one] Pulls { $behind } commit from { $target } and pushes { $ahead } to { $destination }.
   *[other] Pulls { $behind } commits from { $target } and pushes { $ahead } to { $destination }.
}
git-push-confirm-sync-button = Sync
git-push-form-title = Push { $branch }
git-push-multi-title = Push Commits
git-push-form-title-upto = Push { $branch } up to { $commit }
git-push-form-remote = Remote
git-push-form-branch = Branch
git-push-form-commits = Commits
git-push-form-repo-commits = { $count ->
    [one] 1 commit
   *[other] { $count } commits
}
git-push-form-repo-publish = publish
git-push-form-repo-up-to-date = up to date
git-push-form-push-count = Push ({ $count })
git-force-push-multi-confirm = Force push { $count ->
    [one] 1 selected repository
   *[other] { $count } selected repositories
}?
git-force-push-multi-confirm-detail = Each selected repository’s remote branch will be overwritten using --force-with-lease, failing safely if the remote has new commits.
git-fetch-others-failed = Fetch failed in some repositories: { $failed }
git-push-form-tags = Push tags
git-push-form-tags-hint = All local tags
git-push-form-pushing = Pushing…
git-push-form-nothing = No new commits
git-push-form-branch-invalid = Invalid branch name
git-pull-form-title = Pull into { $branch }
git-pull-form-button = Pull
git-pull-form-rebase = Rebase
git-pull-form-rebase-hint = Put local commits after the pulled ones
git-pull-form-pulling = Pulling…
git-pull-form-branch-missing = This remote branch isn’t here yet; fetch first
git-commit-stage-all-confirm = Stage all changes and commit?
git-commit-stage-all-detail = { $count ->
    [one] Nothing is staged. 1 file will be staged and committed.
   *[other] Nothing is staged. { $count } files will be staged and committed.
}
git-commit-stage-all-detail-untracked = { $count ->
    [one] Nothing is staged. 1 untracked file will be staged and committed.
   *[other] Nothing is staged. { $count } files ({ $untracked } untracked) will be staged and committed.
}
git-commit-stage-all-button = Stage and Commit
git-commit-unmarked-confirm = { $count ->
    [one] Commit 1 conflicted file as it is?
   *[other] Commit { $count } conflicted files as they are?
}
git-commit-unmarked-confirm-detail = Git couldn’t merge { $names } automatically. The version in the working tree will be committed as it is, and changes from the other side that it doesn’t contain will be lost.
git-commit-unmarked-confirm-button = Commit This Version
git-commit-push-confirm = Commit and push?
git-commit-push-confirm-scope = { $count ->
    [one] 1 file will be committed to “{ $branch }” and pushed to upstream.
   *[other] { $count } files will be committed to “{ $branch }” and pushed to upstream.
}
git-commit-push-confirm-all = { $count ->
    [one] Nothing is staged. 1 file will be staged, committed to “{ $branch }” and pushed to upstream.
   *[other] Nothing is staged. All { $count } files will be staged, committed to “{ $branch }” and pushed to upstream.
}
git-commit-push-confirm-detail = The commit will be pushed to the upstream branch.
git-commit-push-confirm-button = Commit and Push
git-commit-sync-confirm = Commit and sync?
git-commit-sync-confirm-scope = { $count ->
    [one] 1 file will be committed to “{ $branch }”, then synced with the upstream: pull, then push.
   *[other] { $count } files will be committed to “{ $branch }”, then synced with the upstream: pull, then push.
}
git-commit-sync-confirm-all = { $count ->
    [one] Nothing is staged. 1 file will be staged and committed to “{ $branch }”, then synced with the upstream: pull, then push.
   *[other] Nothing is staged. All { $count } files will be staged and committed to “{ $branch }”, then synced with the upstream: pull, then push.
}
git-commit-sync-confirm-detail = After committing, sync with the upstream: pull, then push.
git-commit-sync-confirm-button = Commit and Sync
git-undo-commit-done = Undid commit { $oid }; its changes are staged
git-undo-commit-done-in = Undid commit { $oid } in “{ $name }”
git-undo-commit-failed = Couldn’t undo the commit: { $error }
git-commit-partial-not-utf8 = “{ $name }” isn’t UTF-8 text, so its changes can’t be partially committed
git-partial-link = “{ $name }” is a symbolic link, so its changes can only be staged, committed or discarded as a whole
git-discard-partial-not-utf8 = “{ $name }” isn’t UTF-8 text, so its changes can’t be partially discarded
git-rollback-nothing-unstaged = No unstaged changes to roll back
git-rollback-occupied = Rolling back would overwrite “{ $name }”. Move it somewhere else first.
git-restore-occupied = “{ $name }” is where a folder has to be restored. Move it somewhere else first.
git-stage-partial-not-utf8 = “{ $name }” isn’t UTF-8 text, so its changes can’t be partially staged
git-stage-failed = Couldn’t update the staging area: { $error }
git-stage-nothing = The current file has no unstaged changes
git-skip-confirm = Skip this commit?
git-skip-confirm-detail = Its changes and any conflicts you have resolved will be discarded, then the remaining commits continue.
git-skip-confirm-button = Skip Commit
git-abort-confirm = Abort { $operation }?
git-abort-confirm-detail = The working tree returns to its state before the operation began, and resolved conflicts are discarded.
git-abort-confirm-button = Abort { $operation }
git-rollback-confirm-one = Roll back changes to “{ $name }”?
git-rollback-confirm-many = Roll back changes to { $count } files?
git-rollback-confirm-detail = Tracked files are restored to the last commit, and untracked files are moved to the { common-trash }.
git-rollback-confirm-detail-remote = Tracked files are restored to the last commit, and untracked files are deleted and can’t be restored.
git-rollback-confirm-detail-index = Unstaged changes in tracked files are discarded and staged changes are kept; untracked files are moved to the { common-trash }.
git-rollback-confirm-detail-index-remote = Unstaged changes in tracked files are discarded and staged changes are kept; untracked files are deleted and can’t be restored.
git-discard-checked-detail = Checked changes are discarded and unchecked changes are kept; untracked files are moved to the { common-trash }.
git-discard-checked-detail-remote = Checked changes are discarded and unchecked changes are kept; untracked files are deleted and can’t be restored.
git-rollback-confirm-button = Roll Back
git-rollback-file-failed = Couldn’t roll back “{ $name }”: { $error }
git-rollback-done = { $count ->
    [one] Rolled back { $count } file
   *[other] Rolled back { $count } files
}
git-rollback-failed = Couldn’t roll back: { $error }
git-rollback-done-in = { $count ->
    [one] Rolled back { $count } file in “{ $name }”
   *[other] Rolled back { $count } files in “{ $name }”
}
git-rollback-failed-in = Couldn’t roll back in “{ $name }”: { $error }
git-read-file-failed = Couldn’t read “{ $name }”: { $error }

## Repository status and file diffs

git-unusable = Can’t use Git: { $error }
git-no-repository-detail = Initialize one to review changes, commit and sync here
git-no-repository-clone = Clone Repository…
git-not-a-repository = The current folder isn’t a Git repository
git-not-on-branch = You’re not on a branch. Check out a branch first
git-no-file-in-tab = The current tab has no file
git-diff-title = { $name } · Diff
git-diff-title-changes = { $name } · Changes
git-diff-title-staged = { $name } · Staged Changes
git-diff-head-unreadable = Couldn’t read the last committed version of “{ $name }”: { $error }
git-diff-index-unreadable = Couldn’t read the staged version of “{ $name }”: { $error }
git-diff-too-large = “{ $name }” is too large; no diff is shown
git-diff-binary = “{ $name }” is a binary file; no diff is shown
git-diff-directory = “{ $name }” is a folder; no diff is shown
git-image-diff-missing = Not present in this version
git-image-diff-read-failed = Can’t read image: { $error }
git-image-diff-zoom = Switch between fit and original size
git-diff-identical = “{ $name }” is the same as in the last commit; no changes
git-diff-line-endings-only = “{ $name }” differs from the last commit only in line endings
git-diff-side-worktree-deleted = Working Tree · Deleted
git-diff-side-worktree-missing = Working Tree · Missing
git-diff-side-head-missing = HEAD · File Doesn’t Exist
git-diff-side-index = Staging Area
git-diff-side-index-missing = Staging Area · File Doesn’t Exist

## Trusting repository configuration

git-trust-confirm = Do you trust the repository “{ $name }”?
git-trust-confirm-detail = This repository runs the programs below automatically during Git operations such as committing and pushing. Trust only repositories from sources you know. If you don’t trust it, change status is still shown, but actions that run these programs, such as committing and switching branches, are unavailable. To stop asking, turn on “Trust All Repositories” in Settings › Git.
git-trust-more = { $count ->
    [one] …{ $count } item in total
   *[other] …{ $count } items in total
}
git-trust-deny = Don’t Trust
git-trust-allow = Trust

## Commit view

git-commit-view-problem = { $problem }. Click Refresh to try again
git-commit-view-loading = Reading repository status…
git-commit-view-empty = Nothing to Commit
git-commit-repository-current = Current
git-commit-group-quiet = Repositories Without Changes
git-commit-empty-in-sync = Up to date with the upstream branch
git-commit-empty-ahead = { $count ->
    [one] 1 commit ahead of the upstream branch
   *[other] { $count } commits ahead of the upstream branch
}
git-commit-empty-behind = { $count ->
    [one] 1 commit behind the upstream branch
   *[other] { $count } commits behind the upstream branch
}
git-commit-empty-diverged = { $ahead } ahead and { $behind } behind the upstream branch
git-commit-empty-unpublished = This branch hasn’t been published yet
git-operation-banner = { $operation } in progress
git-operation-banner-resolved = { $operation } in progress · Conflicts resolved
git-operation-banner-conflicts = { $count ->
    [one] { $operation } in progress · { $count } file has conflicts
   *[other] { $operation } in progress · { $count } files have conflicts
}
git-operation-abort = Abort
git-commit-message-placeholder = Commit message ({ $key } to commit)
git-commit-message-amend-placeholder = Amended commit message
git-branch-picker-placeholder = Search or create a branch
git-merge-branch-picker-placeholder = Merge a branch into “{ $branch }”
git-branch-picker-new = New Branch
git-branch-picker-new-worktree = New Worktree
git-branch-picker-create-row = Create branch “{ $name }”
git-branch-picker-current = Current
git-location-picker-placeholder = Search repositories
git-location-picker-empty = No matching repositories
git-worktree-picker-placeholder = Search worktrees
git-worktree-picker-empty = No matching worktrees
git-location-main-worktree = Main worktree
git-location-only-one = This folder has only one repository and worktree
git-location-this-window = Open in This Window
git-location-new-window = Open in New Window
git-location-remove = Remove Worktree…
git-location-prune = Prune Stale Worktrees
git-location-forget = Remove from List
git-tip-other-worktrees = { $count ->
    [one] 1 other worktree has uncommitted changes
   *[other] { $count } other worktrees have uncommitted changes
}
git-tip-fetch = Fetch from remotes
git-tip-in-sync = Fetch from remotes (in sync with { $upstream })
git-tip-push = { $count ->
    [one] Push 1 commit
   *[other] Push { $count } commits
} to { $target }
git-tip-pull = { $count ->
    [one] Pull 1 commit
   *[other] Pull { $count } commits
} from { $upstream }
git-tip-both = Sync with { $upstream }: pull { $behind }, push { $ahead }
git-tip-publish = Publish Branch: push to a remote and set the upstream
git-tip-publish-to = Publish Branch: push to { $target }
git-tip-both-to = Pull { $behind } from { $upstream }, push { $ahead } to { $target }
git-switch-dirty = Check out “{ $branch }” with uncommitted changes?
git-switch-dirty-detail = { $count ->
    [one] 1 file on “{ $current }” has uncommitted changes.
   *[other] { $count } files on “{ $current }” have uncommitted changes.
}
git-switch-carry = Migrate Changes
git-switch-stash = Stash and Check Out
git-switch-carry-conflict = Checked out “{ $branch }”; some changes conflict and are marked in the working tree. The original changes remain in the stash
git-switch-carry-unapplied = Checked out “{ $branch }”, but the changes couldn’t be applied and remain in the stash: { $error }
git-carry-conflict = Finished { $what }; some uncommitted changes conflict with the pulled changes and are marked in the working tree. The original changes remain in the stash
git-carry-kept = Finished { $what }, but the uncommitted changes couldn’t be restored and remain in the stash
git-switch-failed-restored = { $error } (your uncommitted changes were restored)
git-switch-failed-stashed = { $error } (your uncommitted changes are stashed and can be restored from the stash list)
git-switch-index-kept = The working tree was restored, but the staged versions couldn’t be and remain in the stash
git-switch-drop-failed = The changes were restored, but the stash couldn’t be deleted: { $error }
git-switch-stash-message = Changes on “{ $branch }” before switching branches
git-commit-button-nothing = No Changes to Commit
git-branch-picker-empty = No matching branches
git-branch-picker-recent = Recent
git-branch-picker-favorites = Favorites
git-branch-picker-other = Local
git-branch-picker-remote = Remote
git-commit-button = Commit
git-commit-button-files = { $count ->
    [one] Commit 1 File
   *[other] Commit { $count } Files
}
git-commit-button-all = Commit All
git-commit-push-button = Commit and Push…
git-commit-amend = Amend Last Commit
git-commit-into-fixup = Fixup into { $commit }
git-commit-into-squash = Squash into { $commit }
git-commit-into-pushed = Needs force push
git-commit-undo = Undo
git-commit-next-push = Push
git-commit-next-pull = Pull
git-commit-next-both = Sync
git-commit-next-publish = Publish Branch
git-commit-button-amend = Amend Commit
git-commit-button-rebase = Commit and Rebase
git-commit-button-committing = Committing…
git-commit-button-committed = Committed { $oid }
git-commit-button-continue-rebase = Continue Rebase
git-commit-button-finish-merge = Finish Merge
git-commit-button-finish-cherry-pick = Finish Cherry-Pick
git-commit-button-finish-revert = Finish Revert

## Log

git-log-filter-placeholder = Filter by message or hash
git-log-filter-placeholder-key = Filter by message or hash ({ $key })
git-log-branch-search-placeholder = Branch or tag
git-log-all-branches = All Branches
git-log-local-branches = Local Branches
git-log-remote-branches = Remote Branches
git-log-favorite-branches = Favorite Branches
git-log-filter-local = Local
git-log-filter-remote = Remote
git-log-filter-all = All
git-log-filter-repo = Repository
git-log-filter-branch = Branch
git-log-branch-picker-placeholder = Search branches by name
git-log-filter-author = Author
git-log-filter-file = File { $path }
git-log-clear-filter = Clear Filter
git-log-refreshing = Refreshing…
git-log-refreshed = Log refreshed
git-log-loading = Loading…
git-log-commit-count = { $count ->
    [one] { $count }{ $more } commit
   *[other] { $count }{ $more } commits
}
git-log-uncommitted = Uncommitted Changes
git-log-uncommitted-files = { $count ->
    [one] { $count } file
   *[other] { $count } files
}
git-log-error = Couldn’t Read Commits
git-log-loading-commits = Loading commits…
git-log-no-matches = No Matching Commits
git-log-no-matches-detail = Try a different branch, author, or keyword
git-log-empty = No Commits Yet
git-log-empty-detail = Commits will appear here

## Conflicts when another app modifies a file

git-disk-conflict-compare = Compare
git-disk-conflict-take-disk = Use Version on Disk
git-disk-conflict-keep-mine = Keep My Changes
git-disk-conflict-kept-mine = Kept your changes; the next save will overwrite the version on disk
git-disk-conflict-side-disk = Version on Disk
git-disk-conflict-side-unsaved = Unsaved Changes
git-disk-conflict-identical = “{ $name }” matches the version on disk; the conflict is resolved
git-disk-conflict-compare-title = Compare: { $name }
git-disk-conflict-took-disk-key = “{ $name }” now uses the version on disk. Press { $key } to restore your unsaved changes
git-disk-conflict-took-disk = “{ $name }” now uses the version on disk. Undo to restore your unsaved changes
git-disk-conflict-reloaded = Reloaded “{ $name }”; unsaved changes were discarded
git-disk-conflict-overwrite = Overwrite
git-disk-conflict-modified = “{ $name }” was modified by another app
git-disk-conflict-modified-detail = Saving will overwrite the version on disk with the contents of this window. Consider comparing the two first.
git-disk-conflict-choose-first = “{ $name }” was modified by another app. First choose which version to keep in the conflict notice at the top right

## New Branch and New Worktree dialogs

git-form-base-current-branch = { $name } (current branch)
git-form-base-current-commit = Current commit
git-form-base-commit = Commit { $commit }
git-form-base-existing-branch = Existing branch
git-form-base-current = Current branch
git-form-name-leading-dash = Branch names can’t start with “-”
git-form-name-exists = A branch with this name already exists
git-form-current-branch-held = The current branch can’t be checked out in another worktree
git-form-stale-worktree = Checked out by a stale worktree; prune it first
git-form-other-system = The selected location isn’t on the same system as the repository
git-form-create = Create
git-form-open = Open
git-op-new-worktree = creating worktree “{ $name }”

## Commit actions in the log

git-op-checkout-commit = checking out { $commit }
git-op-cherry-pick = cherry-picking { $commit }
git-op-cherry-pick-commits = { $count ->
    [one] cherry-picking { $count } commit
   *[other] cherry-picking { $count } commits
}
git-op-revert = reverting { $commit }
git-op-reset = resetting “{ $branch }” to { $commit }
git-op-reset-hard = hard resetting “{ $branch }” to { $commit }
git-op-stash-drop = dropping stash “{ $name }”
git-op-stash-drop-all = dropping stashes
git-log-copied-oid = Copied commit hash { $commit }
git-log-copied-short-oid = Copied short commit hash { $commit }
git-log-copied-message = Copied commit message
git-log-copied-ref = Copied “{ $name }”
git-log-detach-confirm = Check out commit { $commit }?
git-tag-checkout-confirm = Check out tag “{ $name }”?
git-branch-picker-tags = Tags
git-log-detach-confirm-detail = You’ll be in a detached HEAD state, not on any branch. To keep commits made in this state, create a branch for them.
git-log-detach-confirm-button = Check Out
git-log-cherry-pick-confirm = Cherry-pick { $commit } onto “{ $branch }”?
git-log-cherry-pick-confirm-detail = Applies the changes from this commit as a new commit on “{ $branch }”.
git-log-cherry-pick-confirm-button = Cherry-Pick
git-log-reset-hard-confirm = Hard reset “{ $branch }” to { $commit }?
git-log-reset-hard-confirm-detail = All uncommitted changes in the working tree and staging area will be discarded, and commits on “{ $branch }” after this commit will no longer belong to the branch. This can’t be undone.
git-log-reset-hard-confirm-button = Hard Reset

## Log tab and file history

git-log-title = Git Log
git-panel-move-to-editor = Move log to editor area
git-panel-move-to-panel = Move log to panel
git-panel-show = Show Git panel
git-panel-hide = Hide Git panel
git-history-title = { $name } · History
git-lines-history-title = { $name }:{ $start }–{ $end } · History
git-log-target-not-loaded = The target commit hasn’t loaded yet. Scroll down the list and try again
git-log-parent-not-loaded = The parent commit hasn’t loaded yet. Scroll down the list and try again
git-log-loading-target = Loading more history… ({ $count })
git-log-no-parent = This is the first commit, so it has no parent
git-log-no-child = No child commit in the list
git-log-diff-back = Back to Log
git-log-diff-hide-files = Hide Files
git-log-diff-show-files = Show Files
git-next-file = Switched to the next file: { $name } ({ $index }/{ $total })
git-previous-file = Switched to the previous file: { $name } ({ $index }/{ $total })
git-press-again-next-file = This is the last change. Repeat to switch to the next file: { $name }
git-press-again-previous-file = This is the first change. Repeat to switch to the previous file: { $name }
git-older-commit = Showing the older commit: { $name }
git-newer-commit = Showing the newer commit: { $name }
git-press-again-older-commit = Last change. Run again to see the older commit: { $name }
git-press-again-newer-commit = First change. Run again to see the newer commit: { $name }
git-diff-side-commit-missing = { $commit } · File Doesn’t Exist
git-diff-side-before-root = Empty · Before Root Commit

## Resolving merge conflicts

git-merge-side-current = Current
git-merge-side-incoming = Incoming
git-merge-side-base = Common Ancestor
git-merge-compare = Compare
git-merge-previous = Previous
git-merge-next = Next
git-merge-mark-resolved = Mark as Resolved
git-merge-complete = Complete Merge
git-merge-ready = All conflicts resolved; the merge can be completed
git-merge-not-utf8 = Can’t merge “{ $name }”: the files aren’t UTF-8
git-merge-accept-all-current = Accept All Current
git-merge-accept-all-incoming = Accept All Incoming
git-merge-card-conflicts = { $count ->
    [one] { $count } conflict
   *[other] { $count } conflicts
}
git-merge-card-resolved = All conflicts resolved
git-merge-compare-title = { $name } · Conflict { $index }
git-merge-all-resolved = All conflicts resolved; the file will be marked as resolved when saved
git-merge-picked-current = { $count ->
    [one] Accepted current; { $count } conflict left
   *[other] Accepted current; { $count } conflicts left
}
git-merge-picked-incoming = { $count ->
    [one] Accepted incoming; { $count } conflict left
   *[other] Accepted incoming; { $count } conflicts left
}
git-merge-picked-both = { $count ->
    [one] Kept both; { $count } conflict left
   *[other] Kept both; { $count } conflicts left
}
git-merge-picked-all-current = { $count ->
    [one] Accepted current in { $count } conflict
   *[other] Accepted current in all { $count } conflicts
}
git-merge-picked-all-incoming = { $count ->
    [one] Accepted incoming in { $count } conflict
   *[other] Accepted incoming in all { $count } conflicts
}
git-merge-picked-all-both = { $count ->
    [one] Kept both in { $count } conflict
   *[other] Kept both in all { $count } conflicts
}
git-merge-no-next = Already at the last conflict
git-merge-no-previous = Already at the first conflict
git-merge-unresolved-left = There are still unresolved conflicts
git-op-mark-resolved = marking “{ $name }” as resolved

## Line changes in the editor

git-change-line = Line { $line }
git-change-lines = Lines { $start }–{ $end }
git-change-added = Added · { $lines }
git-change-modified = Modified · { $lines }
git-change-deleted-at-start = { $count ->
    [one] Deleted { $count } line · Start of file
   *[other] Deleted { $count } lines · Start of file
}
git-change-deleted-after = { $count ->
    [one] Deleted { $count } line · After line { $line }
   *[other] Deleted { $count } lines · After line { $line }
}
git-change-reverted = Rolled back the change
git-change-no-next = Already at the last change
git-no-next-file = Already at the last file
git-no-previous-file = Already at the first file
git-change-no-previous = Already at the first change
git-change-none-at-caret = No change on the current line

## Diff view

git-diff-side-worktree = Working Tree
git-diff-side-worktree-unsaved = Working Tree · Unsaved
git-diff-identical-sides = Both sides are identical
git-diff-none-at-caret = No change at the cursor
git-diff-revert-failed = Couldn’t roll back the change: { $error }

## Change popup

git-change-popup-added = { $count ->
    [one] Added { $count } line
   *[other] Added { $count } lines
}
git-change-popup-deleted = { $count ->
    [one] Deleted { $count } line
   *[other] Deleted { $count } lines
}
git-change-popup-modified = { $count ->
    [one] Modified { $count } line
   *[other] Modified { $count } lines
}
git-change-popup-not-in-head = New file, not in the last commit
git-change-popup-saved = Saved version
git-change-popup-not-saved = Not in the saved version
git-change-popup-more-lines = { $count ->
    [one] { $count } more line not shown
   *[other] { $count } more lines not shown
}

## Commit view file list

git-commit-group-changes = Changes
git-changelist-active = Active
git-changelist-new = New Changelist…
git-changelist-rename = Rename Changelist…
git-changelist-delete = Delete Changelist
git-changelist-set-active = Set Active Changelist
git-changelist-move-to = Move to Changelist
git-changelist-new-title = New Changelist
git-changelist-new-placeholder = Changelist name
git-changelist-new-hint = Stored locally only
git-changelist-rename-title = Rename Changelist
git-changelist-rename-placeholder = New changelist name
git-changelist-rename-hint = Enter to rename
git-changelist-name-empty = Changelist name cannot be empty
git-changelist-name-duplicate = A changelist with that name already exists
git-commit-group-staged = Staged Changes
git-commit-group-conflicts = Conflicts
git-commit-group-untracked = Untracked Files
git-commit-revert-group = Roll Back All Unstaged Changes
git-commit-revert-all = Roll Back All Changes
git-commit-revert-folder = Roll Back Changes in This Folder
git-commit-stage-group = Stage All Changes
git-commit-unstage-group = Unstage All Changes
git-commit-open-deleted = The file was deleted and can’t be opened
git-commit-blocker-conflicts = { $count ->
    [one] { $count } file still has unresolved conflicts
   *[other] { $count } files still have unresolved conflicts
}
git-log-files-changed = { $count ->
    [one] { $count } file changed
   *[other] { $count } files changed
}
git-log-file-binary = Binary

## Blame

git-blame-not-in-repository = The current file isn’t in a Git repository, so blame isn’t available
git-blame-diff-unavailable = This diff isn’t between Git versions, so blame isn’t available
git-blame-failed = Couldn’t load blame: { $error }
git-blame-uncommitted = Uncommitted changes
git-blame-line-uncommitted = This line hasn’t been committed
git-blame-preview-added = Added lines
git-blame-preview-modified = Changed lines
git-blame-open-commit = Show Commit
git-blame-open-hint = { $key }-Click the annotation
git-rebase-not-on-branch = This commit isn’t on the current branch
git-rebase-has-merges = There are merge commits after this commit, so its history can’t be rewritten
git-rebase-moved = The current branch changed in the meantime; try again
git-op-rebase = rebasing interactively
git-op-fixup = fixing up { $commit }
git-op-squash-into = squashing into { $commit }
git-op-rebase-load = reading commits
git-rebase-title = Interactive Rebase
git-rebase-pick = Pick
git-rebase-reword = Reword
git-rebase-edit = Edit
git-rebase-squash = Squash
git-rebase-fixup = Fixup
git-rebase-drop = Drop
git-rebase-button = Rebase
git-rebase-first-squash = The first kept commit can’t be squashed or fixed up
git-rebase-all-dropped = Keep at least one commit
git-rebase-empty-message = A reworded commit needs a message
git-rebase-stopped = Rebase paused. Click Continue Rebase when you’re done
git-rebase-pushed-warning = { $count ->
    [one] 1 of these commits is already pushed; you’ll need to force push afterward
   *[other] { $count } of these commits are already pushed; you’ll need to force push afterward
}
git-rebase-message-placeholder = Set a commit to Reword to edit its message here
git-reword-title = Edit Commit Message
git-reword-commit = Commit
git-reword-message = Message
git-reword-button = Save
git-reword-pushed-warning = This commit is already pushed; you’ll need to force push after saving
git-squash-title = Squash Commits
git-squash-count = { $count } commits
git-squash-button = Squash
git-squash-pushed-warning = Some of these commits are already pushed; you’ll need to force push after squashing
git-rewrite-not-on-branch = Selected commits must all be on the current branch’s linear history
git-op-squash = squashing commits
git-op-reword = editing the commit message
git-op-drop-commit = dropping commit { $commit }
git-op-drop-commits = dropping { $count } commits
git-drop-commit-confirm = Drop “{ $subject }”?
git-drop-commits-confirm = Drop { $count } Selected Commits?
git-drop-commit-confirm-detail = Its changes will be removed from the current branch.
git-drop-commits-confirm-detail = Their changes will be removed from the current branch.
git-drop-commit-confirm-later = { $count ->
    [one] 1 later commit will be reapplied.
   *[other] { $count } later commits will be reapplied.
}
git-drop-commit-confirm-pushed = This commit is already pushed; you’ll need to force push afterward.
git-drop-commits-confirm-pushed = Some commits are already pushed; you’ll need to force push afterward.
git-drop-commit-confirm-button = Drop Commit
git-merge-three-pane = Three-Way
git-merge-panes-not-utf8 = Can’t show a three-way merge for “{ $name }”: the file isn’t UTF-8
git-merge-close-three-pane = Exit Three-Way
git-merge-side-result = Result
git-merge-review-parent = Parent · { $commit }
git-merge-review-result = Merge Result
git-rebase-hint = ↑↓ select · { $alt }↑↓ move · P R E S F D set action
git-merge-conflict-title = Conflict { $index } of { $count }
git-merge-edit-conflict = Edit Manually
git-combined-title = Uncommitted Changes
git-combined-select-file = Select a file in the diff first
git-combined-no-text-change = No text changes
git-combined-no-image-change = No image changes
git-combined-comparing = Comparing…
git-combined-empty = No uncommitted changes
git-combined-files = { $count ->
    [one] { $count } file
   *[other] { $count } files
}
git-combined-open-file = Open File
git-combined-open-diff = Open in Diff Tab
git-combined-previous = Previous Change
git-combined-next = Next Change
git-combined-collapse-files = Collapse All Files
git-combined-expand-files = Expand All Files
git-generate-prompt-failed = Cannot access the commit message prompt: { $error }
git-tab-commit = Commit
git-tab-stash = Stash

# 上游新增（同步合入，功能未启用前休眠）
git-tag-new-title = New Tag
git-tag-new-message = Message
git-tag-new-message-placeholder = Optional. Leave empty for a lightweight tag
git-tag-new-invalid = Tag names contain no spaces and don’t start with “-”
git-tag-new-exists = A tag with this name already exists
git-log-file-restored = Restored “{ $name }” from { $rev }
git-log-file-restore-failed = Couldn’t restore the file: { $error }
git-force-push-to-confirm = Force push to “{ $remote }/{ $target }”?
git-force-push-to-confirm-detail =
    Replacing the remote branch with “{ $source }” may discard remote-only commits.
    Git will reject the push if the branch differs from the preview.
git-force-push-create-detail =
    Git will create the remote branch from “{ $source }”.
    If the branch already exists, Git will reject the push.
git-push-form-force = Force push
git-push-form-force-hint = --force-with-lease
git-log-select-hint = to toggle
git-log-select-clear = Clear
git-log-select-apply = Apply
git-log-select-empty = No matches
git-log-repositories-all = All repositories
git-log-repositories-count = { $count } repositories
git-commit-graph-slow = Loading Git log for “{ $name }” was slow
git-commit-graph-slow-detail = Building Git’s commit-graph index speeds up commit graph loading.
git-commit-graph-build = Build Index
git-commit-graph-building = Building commit-graph index for “{ $name }”…
git-commit-graph-done = Built commit-graph index for “{ $name }”
git-commit-graph-failed = Couldn’t build commit-graph index for “{ $name }”: { $error }

git-conflict-use-current = Accept Current
git-conflict-use-current-target = Accept Current ({ $target })
git-conflict-use-incoming = Accept Incoming
git-conflict-use-incoming-target = Accept Incoming ({ $target })
git-conflict-resolve-current-one = Accept Current Version for “{ $name }”?
git-conflict-resolve-current-many = { $count ->
    [one] Accept Current Version for { $count } Conflicted File?
   *[other] Accept Current Version for { $count } Conflicted Files?
}
git-conflict-resolve-incoming-one = Accept Incoming Version for “{ $name }”?
git-conflict-resolve-incoming-many = { $count ->
    [one] Accept Incoming Version for { $count } Conflicted File?
   *[other] Accept Incoming Version for { $count } Conflicted Files?
}
git-conflict-resolve-detail = Working tree changes in the selected files will be overwritten with the chosen version and marked as resolved. This can’t be undone.
git-conflict-resolve-detail-target = Working tree changes in the selected files will be replaced with the version from “{ $target }” and marked as resolved. This can’t be undone.
git-conflict-resolve-detail-rebase = During a rebase, “Current” is the target base ({ $ours }) and “Incoming” is the commit being replayed ({ $theirs }). Working tree changes in the selected files will be overwritten and marked as resolved. This can’t be undone.
git-op-accept-current = { $count ->
    [one] Accept current version ({ $count } file)
   *[other] Accept current version ({ $count } files)
}
git-op-accept-incoming = { $count ->
    [one] Accept incoming version ({ $count } file)
   *[other] Accept incoming version ({ $count } files)
}
git-op-mark-resolved-many = { $count ->
    [one] Mark { $count } file as resolved
   *[other] Mark { $count } files as resolved
}
