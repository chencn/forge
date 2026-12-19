# Contributing to winc

Thank you for helping improve winc. This guide explains how to propose a change and what a pull
request needs before it can be merged.

## Before You Start

- Search the existing issues and pull requests first.
- Every pull request resolves an issue. If there is none yet, open one first; for a larger change,
  such as a new feature, a new module, or a change to the rendering pipeline, discuss it there
  before writing code.
- Report security problems privately as described in [SECURITY.md](https://github.com/DEEIX-AI/Winc/blob/HEAD/.github/SECURITY.md), not in a public
  issue.
- Read and sign the [Contributor License Agreement](https://github.com/DEEIX-AI/Winc/blob/HEAD/.github/CLA.md). On your first pull request, a bot asks
  you to sign it by commenting on the pull request.

## Issues

Open issues from the [issue forms](https://github.com/DEEIX-AI/Winc/issues/new/choose), also when
writing them with a tool, and keep the headings: the forms set the issue type, and a workflow labels
each issue by its answers. An issue written without a form is marked `status: needs template` until
it is edited to follow one.

| Label | Meaning |
| --- | --- |
| `area: …` | The part of winc concerned, from the Area field |
| `platform: …`, `arch: …` | The system and processor, from the Platform field |
| `status: needs template` | Not written with a form; cleared once it is edited to follow one |
| `status: needs info` | Waiting for the author; closed after 14 days without a reply and reopened when the author replies |
| `duplicate`, `wontfix` | Closed as a duplicate, or as not planned |

Maintainers track progress and priority in the project, and can mark an issue with a comment that
starts with `/needs-info` (followed by what is missing), `/duplicate #123` or `/wontfix`; the last
two also close it.

The labels are defined in [labels.json](labels.json).

## Branches

- `dev` is the development branch and the repository's default branch. Fork the repository, create
  a branch from `dev`, and open your pull request against `dev`.
- `main` holds released code. Only maintainers merge `dev` into `main`, and a version change merged
  into `main` starts a release. Pull requests from contributors against `main` are retargeted to
  `dev` or closed.

## Setting Up

winc builds with Rust 1.99.1; `rust-toolchain.toml` selects the toolchain and installs rustfmt and
clippy.

```bash
cargo run --release                 # build and run
cargo xtask test                    # test the crates changed since HEAD on macOS and Linux
```

## Before Opening a Pull Request

CI checks formatting and runs clippy, the tests, and the documentation build on macOS, Linux, and
Windows for every pull request that changes code. Run the same checks locally first; all of them
must pass without warnings:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask test --all              # macOS and Linux
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

On Windows, run the workspace tests with the command used by CI.

```powershell
cargo test --workspace --locked --no-fail-fast
```

If your change can affect startup time, memory use, or scrolling, also run `cargo xtask bench` and
include the results in the pull request.

## Guidelines

- Keep each pull request focused on one change. Do not mix in unrelated refactoring or formatting.
- Run `cargo fmt` before committing. `rustfmt.toml` holds the settings, and CI rejects code that
  is not formatted.
- Add tests for fixed bugs and new behavior. Tests check behavior, not appearance: show visual
  changes with before and after screenshots in the pull request rather than tests for colors,
  animations, or layout details. A test counts as low value if any one of these three is true —
  leave it out of the pull request:
  - **Unlikely to regress.** The behavior it checks almost never breaks.
  - **Harmless on failure.** If it did fail, nothing serious would go wrong.
  - **Slow.** It noticeably slows down the test suite.

  Rules that go with this:
  - **Keep these:** tests that guard against data loss, writing to the wrong target, or state
    corruption.
  - **How many:** one or two focused tests per feature at most. Zero is fine.
  - **Expectations:** never write wrong behavior into a test as the expected result.
  - **Cleanup:** delete throwaway tests before committing. Remove tests that a change makes
    obsolete. Ask before deleting or weakening a test that still applies.
- Follow the structure of the surrounding code: put logic in the crate that owns it (see the crate
  table in the [README](https://github.com/DEEIX-AI/Winc/blob/HEAD/README.md)), and keep platform-specific code behind the existing platform
  modules.
- Avoid new dependencies unless they are clearly needed. winc keeps its binary small and its startup
  fast, so every dependency is weighed against that.
- Interface strings live in the Fluent bundles of `winc-i18n`. Add new strings in English
  (`en-US`), Simplified Chinese (`zh-CN`) and Traditional Chinese (`zh-Hant`).
- Write comments in a formal, neutral style, wrapped at 100 columns. Describe what the code does and
  why, not how it changed over time.

## Commit Messages

Write every commit subject, and every pull request title, in the form `type: subject`:

- `type` is one of `build`, `chore`, `ci`, `docs`, `feat`, `fix`, `perf`, `refactor`, `revert`,
  `style`, or `test`, in lowercase, followed by a colon and one space. There is no scope in
  parentheses.
- `subject` describes the change in the imperative mood, in printable ASCII: English letters,
  digits, spaces, and ASCII punctuation such as `,` `.` `;` `(` `)` `"`. Non-ASCII characters,
  such as CJK text, full-width punctuation, or emoji, are rejected.
- The body, if any, is free-form. Explain why the change is needed, and wrap it at 72 columns.

Examples:

- `feat: add a minimap to the editor`
- `fix: keep the cursor column after undo`
- `perf: reuse glyph caches across frames, halving redraw time`
- `docs: explain the release workflow`

Pull requests are squash-merged into `dev`, so the pull request title becomes the commit message.
CI checks the title and the subject of every commit in the pull request, and the check fails until
they match. Some subjects that Git and GitHub write themselves are exempt:

- merge commits, for example after merging `dev` into your branch to resolve conflicts;
- reverts written by `git revert` or the GitHub Revert button (`Revert "feat: ..."`);
- autosquash commits (`fixup! ...`, `squash! ...`, `amend! ...`);
- for pull requests from `dev` into `main`, which are merged with a merge commit, titles that start
  with `Merge`.

To fix a commit subject, reword it with `git commit --amend` or `git rebase -i`, then force-push
your branch.

## Pull Request Review

A maintainer reviews every pull request that is ready for review; drafts are not reviewed. The
checks "CI", "Commit messages", and "CLA" must pass before a pull request is merged; a pull request
into `main` must also pass "Source branch" and "Release version". Maintainers may ask for changes,
or close a pull request that does not fit the project's direction.

A pull request becomes a draft when either of these is missing:

- A linked issue: write `Fixes #123` in the description, or link the issue under Development.
  Without one, the pull request becomes a draft at once.
- The CLA signatures of all commit authors. If any is still missing 30 minutes after the pull
  request is opened, it becomes a draft.

Once both are in place, a pull request made a draft this way is marked ready for review again.

A draft, whoever made it one, is closed 7 days after it became a draft or was reopened. Reopen
it when it is ready; it is closed again if it stays a draft for another 7 days.

## License

By contributing, you agree to the [Contributor License Agreement](https://github.com/DEEIX-AI/Winc/blob/HEAD/.github/CLA.md), and your contributions
are licensed under the [GNU General Public License, version 3 or later](https://github.com/DEEIX-AI/Winc/blob/HEAD/LICENSE).
