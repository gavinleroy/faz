# Faz — Design

Companion to [README.md](README.md). Records the architecture decisions for the MVP and the
seams left open for later expansion. Guiding rule: **simple first**, structure later.

## Big picture

Faz is a **headless engine with two frontends** — the ratatui TUI (`faz`) and a local web
app (`faz web`) — distributed and configured entirely through Nix. A project author calls
`buildFazProject` in their flake; the result is a **wrapped `faz` binary** with the project's
configuration baked in. They drop it into a dev shell, hand the shell to anyone, and that person
runs `faz` — no discovery, no runtime eval, no config files in the repo.

Crate layout (module layers, deliberately not a cargo workspace — "simple first"):
`src/core/` is the engine and knows nothing of rendering (watcher supervision + vt100 grid +
log ring + auto-rescan in `engine.rs`; the review scanner/write-back; grouping; context;
status; gitreview); `src/tui/` and `src/web/` are thin frontends that own an `Engine` and
call `Engine::tick()` from their own loops; `web/` holds the SolidJS SPA the web frontend
serves. The boundary is checkable: nothing in `src/core/` imports ratatui or axum.

Two windows, cycled with ←/→ (the To Do window was folded into Discussions — one list,
grouped by who it concerns):

- **Discussions** — every CR as an iMessage-style chat, grouped:
  `Problems` (comments crs can't parse, selectable rows with an info pane) → you → everyone
  else alphabetically → `Unassigned`. A CR sits with whoever's move it is: its recipient, or
  its reporter once it is an XCR. `CR`/`XCR` > `CR-soon` > `CR-someday` within each group.
  Rows naming you carry a warning-colored `●`, and the header tab shows an `●N` attention
  badge visible from any window.
- **Building** — streams the raw output of a project-defined *watch command* (PTY).

Keys: ←/→ cycle window · ↑/↓ select · Enter/`e` `$EDITOR` · `r` reply
(threads only; Shift/Cmd/Alt+Enter sends — plain Enter never; Esc cancels) ·
`x` context · `c` complete · PgUp/PgDn scroll the chat (never the list) ·
`t` theme picker · `q` quit. (`R` still forces a full rescan but is unlisted — auto-rescan
makes it unnecessary; it survives as an escape hatch for platforms where file watching fails.)

Discussions is width-aware: list stacks above the chat under 120 columns, splits
side-by-side on wider terminals (a setting/toggle is an open CR).

**Themes** (`ratatui-themes` crate, semantic palette slots): light by default —
Catppuccin Latte. Resolution: `FAZ_THEME` env var (`light`, `dark`, or any theme name like
`solarized-light`) > the picker-saved theme (`~/.config/faz/theme` — personal preference
lives per-user, never in the shared manifest) > OSC-11 background probe via `terminal-light`
(semi-portable; the trick bacon uses — dark terminals get Catppuccin Mocha) > light fallback.
`t` opens a centered picker overlay: every theme listed by name with a light/dark tag,
selection live-previews on the whole UI, Enter keeps + persists, Esc reverts.

**Mouse**: capture is enabled (without it, terminals translate the wheel into arrow keys in
the alternate screen — trackpad scrolling used to change the selection). Wheel scrolls the
thread in Discussions (the reply editor is a separate layout region, so it stays pinned while
composing), moves the selection in To Do, navigates the theme picker. Trade-off: native
text selection needs Shift/Option held. Kind colors map to palette semantics: CR=error,
XCR=success, CR-soon=warning, CR-someday=info; selection uses the palette's selection color; chat messages
are outlined rounded bubbles (accent border for yours, muted for others — outline, not fill,
per review feedback). Note: themes required ratatui 0.30 (ratatui-themes
builds on ratatui-core; 0.29's Color is a different type).

## Nix layer

### `mkFazShell` — the primary interface

A drop-in `mkShell` replacement: it takes **every mkShell argument unchanged** — packages,
buildInputs, nativeBuildInputs, extra attributes as env vars — plus exactly one addition,
`watcher`. The shell's inputs feed the watch command's PATH and env; the configured `faz`
command is injected into the shell.

```nix
devShells.default = fazFlake.lib.${system}.mkFazShell {
  name     = "my-project";
  watcher  = "cargo watch -x check";      # a *resident* watch command
  packages = [ pkgs.cargo pkgs.rustc pkgs.cargo-watch ];
  env      = { RUST_BACKTRACE = "1"; };
};
# anyone entering the shell just runs: faz
```

### `buildFazProject` — the building block underneath

Returns a wrapped `faz` binary for setups that don't want the shell integration
(e.g. `nix run`, CI, custom shells). Takes `{ watcher, environment = { packages, env }, name }`.

Mechanics:

1. `environment` is baked into a `writeShellApplication` wrapper (`faz-watcher`) whose
   `runtimeInputs` provide the PATH and `runtimeEnv` the variables. Hermetic: the watcher works
   even outside the dev shell (`nix run`), and survives shell drift.
2. A JSON **manifest** is written to the store:
   `{ schemaVersion: 1, name, watcher: { exec: "/nix/store/.../bin/faz-watcher" } }`.
3. The `faz` binary is wrapped with `wrapProgram --set FAZ_MANIFEST <manifest>`, and
   `meta.mainProgram = "faz"` is set so `nix run` finds the binary regardless of the
   derivation name.

Everything is resolved at *shell-build time*. The binary never evaluates Nix. `schemaVersion`
is the growth seam (error parsers, multiple jobs, CR settings later).

Known trade-offs, accepted:

- Editing `watcher` in the flake requires re-entering the shell (direnv makes this automatic).
- The watcher wrapper prepends its own PATH but otherwise inherits the ambient environment.

### Environment form

`environment` is a `{ packages, env }` attrset, **not** a devShell derivation — mkShell output
is not runnable. `mkFazShell` erases the duplication concern: the shell and the watcher are
declared once, together.

## Runtime (Rust / ratatui)

Startup:

1. Read `FAZ_MANIFEST`. Absent → CR-panel-only mode (works in any repo; adoption path).
2. Find project root: walk up from cwd to `.git` (fallback: cwd). The one thing that cannot be
   baked at build time.
3. Spawn `watcher.exec` under a **PTY** (tools see a terminal: colors, live output), cwd = root,
   own process group.

Building window:

- Raw PTY bytes feed a **vt100 terminal emulator** whose screen grid the pane renders —
  clears, cursor movement, and colors behave like a real terminal (cargo-watch's between-run
  screen clears actually clear; indexed/RGB colors pass through; vt100 default colors stay
  unset so the theme's base shows through). The emulator resets on watcher respawn and
  resizes with the terminal.
- In parallel, ANSI-stripped lines land in the **line-framed ring buffer** — the seam future
  structured-error parsers fold over. Display and parsing are separate consumers of the same
  transport. Scrollback navigation in the pane is still a later upgrade.
- Status line derived from child state: running / exited(code) / restarting-in-Ns (attempt N).
- Supervision: SIGWINCH → PTY resize. The watcher should always be running: when it exits
  for any reason, faz respawns it with exponential backoff (500ms doubling to a 30s cap, no
  retry cap; a run that survived 30s resets the backoff). Teardown lives in `Drop` on the
  watcher handle — SIGTERM to the process *group* (portable-pty setsids the child, so
  pid == pgid), 200ms grace (per review: SIGTERM lands in tens of ms, so quit feels instant
  while cleanup stays guaranteed), SIGKILL — so error exits reap the subtree too.

### Deliberately deferred (researched 2026-07, see decision log)

- **No per-save `nix build` watch loop.** Sandboxed derivation builds are non-incremental and
  each dirty-tree build re-copies the worktree to the store; per-keystroke hermetic builds are a
  latency dead end. The user-supplied watch command *is* the fast loop. A manual hermetic
  `faz build` truth lane can come later.
- **No LSP harvesting.** `workspace/diagnostic` pull is unimplemented across major servers,
  LSP has no "diagnostics done" signal, and it never sees link/test/build-phase errors.
  Later direction is the inverse: serve Faz's diagnostics *as* an LSP server (bacon-ls pattern).
- **No structured errors yet.** Later plan: tiered adapters (native JSON > SARIF > errorformat
  regex), generation-counter diagnostic lifecycle (never clear at build start), path remapping.

## Review windows — settled 2026-07-02

**The CR language is [crs](https://github.com/mbarbin/crs)'s** (since 2026-12-30; faz's own
dialect before that). Faz holds no grammar: `src/core/crs.rs` runs `faz-crs`
(`crs-bridge/faz_crs.ml`), a small OCaml executable linked against the `crs.crs-parser`,
`crs.cr-comment` and `file-rewriter` libraries.

- **Why a bridge and not the `crs` CLI**: the CLI can list CRs (`crs grep --sexp`) but has no
  editing commands, and it only sees git-tracked files, while faz must show CRs in brand-new
  ones. The libraries expose what is needed: parsing one file, and the exact location of every
  header element.
- **Protocol**: `parse ROOT` takes NUL-separated paths and prints JSON;
  `reply|status|remove FILE LINE DIGEST …` prints the edited file, which faz writes. `DIGEST`
  is crs's digest of the comment, so a comment that changed since the scan is refused.
  After a reply the result is parsed again, and refused if the comment no longer reads as the
  old text plus the reply (a `*/` or a CR marker in the draft).
- **Two adaptations**, both in the bridge. (1) crs has no `%` comments, which LaTeX reviews
  need: files containing `%` are parsed a second time with `%` and `#` exchanged, which keeps
  every offset valid. Upstream support would remove this. (2) To crs, consecutive line comments
  are one comment, so a CR directly under another is also part of the first one's text; faz
  ends each CR where the next begins, so completing one never deletes its neighbor.
- **Meaning**: `CR a:` is unassigned; `CR a for b:` is b's; `XCR a for b:` is addressed and a's
  again. An XCR is a state, not a reply. Soon/someday never block; XCRs and invalid CRs do.
- **Messages**: crs leaves the text free-form. For the chat view only, a paragraph opening with
  `name:` starts a new message when `name` appears in some CR header or is you.
- **Packaging**: `nix/crs.nix` builds crs and the dependencies nixpkgs lacks from their opam
  release tarballs. The bridge's path is compiled into faz (`FAZ_CRS_BUILTIN`); `FAZ_CRS`
  overrides it. If it can't run, `faz status` exits 2 rather than reporting no reviews.
- **Identity** (who is "me" — used for attention *and* signing replies): the
  GitHub username, since that's the name teammates address you by in CR tags. Resolution:
  `FAZ_USER` env var (explicit override) > `git config github.user` > the gh CLI's logged-in
  account (`~/.config/gh/hosts.yml`, no network) > `git config user.name` (first token) >
  `$USER`; always lowercased. Authorship is always explicit in the marker — the writer
  names themselves — so no `git blame` inference exists anywhere.
- **Attention** = your name in the header, as reporter or recipient. Deterministic; no
  read-state needed.
- **Discussions** = all threads (left list) + chat of the selected thread (right): your
  messages right-aligned, others left-aligned; header shows `reporter → recipient` and file:line.
- **Jump**: `e` (and Enter in Discussions) suspends the TUI, runs `$EDITOR +<line> '<file>'`
  via `sh -c` (so EDITOR values with flags work), resumes, and rescans. Editors not accepting
  `+line` (VS Code's `-g file:line`) need a shim for now.
- **Reply from the TUI**: `r` in Discussions opens a real editor in the chat
  (`ratatui-textarea`): full cursor movement, soft word-wrap, undo, multi-line — plain Enter
  inserts a newline. The editor grows with the draft up to half the pane. A *modified*
  Enter sends — plain Enter never does (too easy to fat-finger; it shows the send hint
  instead). Shift+Enter and Cmd+Enter work in terminals speaking the kitty keyboard protocol
  (faz enables it when `supports_keyboard_enhancement` says so — Ghostty, kitty, WezTerm,
  iTerm2 3.5+); Alt+Enter (ESC CR) works everywhere and is the advertised key on legacy
  terminals. Esc cancels. Sending appends
  a blank comment line and a `<me>: <text>` paragraph to the comment, reusing its own style
  (line leader, `*` margin, or the indentation of a block comment, before its closer).
- **Addressed / reopen** (`a` in Discussions): switches the marker between `CR` and `XCR`.
- **Markdown**: comment text *is* markdown. The scanner preserves line structure
  (continuations join with newlines; blank comment lines are paragraph breaks), and the chat
  renders it via `tui-markdown` inside the bubbles, with a theme-mapped `StyleSheet`
  (code = selection bg, headings = accent bold, links = info underlined, blockquotes =
  muted italic) — the crate's defaults are dark-terminal-only (code white-on-black). This supersedes the earlier
  join-with-spaces rule the right way: prose continuation lines are CommonMark soft breaks
  (they flow like a single line), while lists/headings/code keep their structure. Multi-line
  replies are written one comment line per draft line.
- **Complete** (`c` in Discussions): deletes the whole comment from the source
  file. Permission: only the *reporter* or the *recipient*; anyone else gets a refusal
  notice. Two-step confirm (`c` then `c` again; any other key cancels) since it deletes
  source lines. Same digest check as replies before writing.
- **Context view** (`x` in Discussions): full-body *read-only* overlay of the thread's file,
  opened centered on the discussion. Comment lines of every discussion are collapsed to 💬
  markers — the active one is a full-width band in the theme's *warning* color (yellow in
  most palettes) with bold inverted text; others recede to muted italic. The discussion text
  lives in the thread panel, not here. Real file line numbers (gaps mark the collapsed comments, and match `$EDITOR`).
  Scrollable (arrows/PgUp/PgDn/wheel); Esc/`x` closes. No editing — that's `$EDITOR`'s job.
- **Rescan**: automatic. One full scan at startup; a recursive `notify` watcher then feeds a
  debounced (250ms) dirty set and changed files are re-parsed and spliced into the review
  state — external edits, new files (including not-yet-`git add`ed ones), and deletions
  update the panel live. Events honor the root `.gitignore` plus a hard denylist
  (.git/.faz/target/node_modules/.direnv/result*); applying defers while a reply draft is
  open so the list can't shift under it, and clears any pending complete-confirmation.
  Manual `R` (full rescan) and the post-editor/post-reply rescans remain.
- **Scan criterion**: every non-gitignored text file, whole — no size cap (per review: a CR
  in a large generated file must not be invisible). Binary = contains a NUL byte. `ignore`
  crate only; `git ls-files` was rejected because it misses new files not yet added.

## Decision log

| Date | Decision |
|------|----------|
| 2026-07-01 | Two-lane research done; per-save `nix build` and LSP harvesting rejected for MVP (full research in brainstorm workflow wf_1904bff7-f0a). |
| 2026-07-02 | `buildFazProject` returns wrapped faz binary; manifest via `FAZ_MANIFEST`; distribution = dev shell. |
| 2026-07-02 | Watch command is resident; PTY + raw stream; line-framed ring buffer as parser seam. |
| 2026-07-02 | TUI: three windows (To Do, Discussions, Building), ←/→ to cycle. |
| 2026-07-02 | CR detection = comment-leader regex; orphan XCR = flagged error; author via git blame (later removed); identity FAZ_USER > git user.name > $USER; jump via `$EDITOR +line`. |
| 2026-07-02 | `mkFazShell` (mkShell replacement) is the primary interface; `buildFazProject` underneath; `meta.mainProgram` fixes `nix run`. |
| 2026-07-02 | To Do Enter jumps to the Discussion; in-TUI XCR replies (`r`, validated write-back); width-aware Discussions split (<120 cols stacks); comment text renders as a single line. |
| 2026-07-02 | Send guarded: modified Enter only (Shift/Cmd via kitty protocol, Alt universally); chat pane scrolls independently via PgUp/PgDn; identity = GitHub username first (FAZ_USER override). |
| 2026-07-02 | `CR <owner> for <assignee>:` two-name syntax; `c` completes a thread (owner/assignee only, double-`c` confirm, deletes thread lines from source). Notices preempt footer hints (clipping fix). |
| 2026-07-02 | Themes via ratatui-themes (ratatui bumped 0.29→0.30 for it): light default (Latte), OSC-11 dark detection (terminal-light), FAZ_THEME override, `t` cycles. |
| 2026-07-03 | Per in-code review: chat messages are outlined rounded bubbles (not color fill); compose input wraps/grows instead of running off the pane. |
| 2026-07-03 | Compose is a real editor (ratatui-textarea: cursor moves, stable wrap, multi-line). Comment text = markdown, rendered via tui-markdown; scanner preserves line structure (supersedes join-with-spaces); multi-line replies write continuation lines. |
| 2026-07-03 | Markdown styles mapped to theme palette via tui-markdown StyleSheet (its defaults painted dark-only backgrounds — the "italics have a background" report). Verified faz emits true SGR italics. Theme picker tracked as CR-soon. |
| 2026-07-03 | Mouse capture on: wheel scrolls the thread (root cause of "trackpad changes selection": alternate-screen arrow translation). `t` = live-preview theme picker overlay, persisted to ~/.config/faz/theme. |
| 2026-07-03 | `x` = read-only code-context overlay: discussions collapsed to 💬 markers, real line numbers with gaps, centered on the active thread. Read-only per review decision — editing stays in $EDITOR. |
| 2026-07-03 | To Do window removed. Discussions groups: Problems → For you (name in any marker; `XCR a for b:` = ping) → Everything else; kind order within groups; ● dots + header ●N badge. Orphans are selectable rows (info pane, e/x work). |
| 2026-07-03 | Per review: quit grace cut to 200ms; watcher auto-restarts on exit (500ms→30s backoff, healthy-run reset, countdown + attempt in Building title). Agreed next: notify-based auto-rescan; scan all git-tracked files (drop 512KB cap, `git ls-files`). |
| 2026-07-03 | Auto-rescan shipped (notify, 250ms debounce, per-file splice, deferred while composing). Size cap dropped; criterion = not-gitignored + not-binary (`git ls-files` rejected — misses new files). |
| 2026-07-03 | Building pane upgraded to a vt100 emulator grid (raw PTY chunks; ring buffer kept as parser seam). Screen clears and colors render faithfully; closes the ANSI-stripping CR. |
| 2026-07-03 | Semantics fix: `CR <author>:` = writer is both author and assignee (never someone else's name); `git blame` inference removed entirely. `mkFazShell` = all mkShell args + only `watcher`; buildInputs/nativeBuildInputs join the watcher PATH, extra attrs are env vars. |
| 2026-07-03 | `faz status`: CI gate for "CRs never reach main" — exit 1 while CRs/orphan XCRs remain; per-user action counts (`  user: N` lines + `--json`); CR-soon/CR-later invisible to it (user decision). `.fazignore` (gitignore syntax) excludes docs/demos from scanning — README/DEMO examples were polluting the panel and status. |
| 2026-07-03 | `faz review start|end`: reader workflow — branch `review-<user>-<HEAD-short>`, base branch + start commit remembered in git branch config; `end` commits "review", refuses empty reviews, pushes, `gh pr create` (best-effort: push survives gh failure, exit 1), returns to base. Wrapped faz carries git+gh on PATH. |
| 2026-07-03 | `faz whoami` (name + source, exit 1 when unset); identity shown in Discussions title; list regrouped BY ASSIGNEE — `(you)` group first, others alphabetical, kinds within; `$USER` fallback removed (identity = FAZ_USER or git config only; identity-less faz is read-only with guidance). |
| 2026-07-03 | GitHub review bot ships as a Nix artifact: `lib.reviewBotWorkflow` (writeText of the Actions YAML: on review-* PRs, request reviewers from `faz status --json`, author filtered, comment fallback) + `lib.installGithubBot` shellHook snippet (materialize-if-missing, warn-on-drift, never clobber — pre-commit-hooks.nix pattern). Composes via ordinary `shellHook` arg; mkFazShell contract untouched. |
| 2026-07-04 | Second enforcement artifact set: `fazGateWorkflow` (all PRs run `faz status`; red X on open reviews) + `fazRuleset` (repo ruleset JSON, ~DEFAULT_BRANCH: PRs-only + faz-gate required — workflows can't prevent pushes, rulesets can; applied once via printed `gh api` command). `installGithubActions` materializes all three (bot kept as alias `installGithubBot`). |
| 2026-07-04 | Ruleset auto-apply: the install hook now tries the API on every shell entry — silent skip when any prerequisite is missing (git repo, gh login, GitHub remote), list-check before POST (no duplicates), per-clone success stamp `.git/faz-ruleset-applied` (zero network after), non-admin refusal prints the manual `gh api` command and retries next entry. `FAZ_GH` env override doubles as the test seam; verified by 15 stub-gh scenario tests. |
| 2026-07-04 | GitHub artifacts extracted from nested flake strings to concrete files in `gh/` (`faz-review-bot.yml`, `faz-gate.yml`, `faz-ruleset.json`, `install.sh`) — real YAML/JSON/shell, editable and lintable, no `''${{ }}` escaping. Flake lifts them with `readFile`; the shellHook is `install.sh` with `@var@` placeholders spliced by `builtins.replaceStrings` (pinned git/gh, template store paths, shell-escaped ruleset name). Ruleset name single-sourced from the JSON via `fromJSON`. Render diffed byte-level against the old inline version; 15 stub-gh tests and consumer materialization re-pass. |
| 2026-07-04 | CI for the faz repo itself: `.github/workflows/ci.yml` (on push to main + all PRs) with two required-context jobs — `tests` (`nix flake check`; buildRustPackage runs cargo test) and `pipeline` (`ci/pipeline.sh`: scratch consumer flake → mkFazShell → materialization → status gate attribution/JSON → ruleset auto-apply against stub gh). `.github/ci-ruleset.json` makes both checks required on the default branch (applied once via `gh api`; note: required checks also block direct pushes). `ci/` added to `.fazignore` (test fixture contains a literal CR marker). |
| 2026-07-13 | Commit gates for the web stack. SPA is **TypeScript strict** (`tsc --noEmit`) + **Biome 2.4.15** (formatter + linter — matched to nixpkgs so no npm/nix version drift). `hooks/pre-commit` (tracked) runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `pnpm check` (biome + tsc) — auto-installed into `.git/hooks/pre-commit` by `mkFazShell`'s `shellHook = installPrecommit`, same install-if-missing / warn-on-drift / never-clobber treatment as `installGithubActions`. `lib.installPrecommit` exported for consumers. `checks.<sys>` grew `fmt`, `clippy`, `web` (overrides of `faz-unwrapped` / `webDist` with a different check/build phase), so `nix flake check` — and therefore GitHub CI, which runs it — fails on any regression a developer bypasses locally. `<dialog>` for Context modal (native Escape + backdrop-click, one biome-ignore for the false-positive click-key-events rule); other a11y warnings fixed (button types, drawer header as `<button>`). |
| 2026-07-13 | `faz web` + the core split. Crate re-laid as module layers (`src/core` / `src/tui` / `src/web` — not a workspace, per "simple first"): `Engine` extracted from app.rs (supervision, vt100, `LogLine` ring w/ monotonic `seq`, debounced auto-rescan, `hold_rescan` for composing frontends); `Engine::tick() -> Ticked{review,log,status,error}` is the whole frontend contract. `WatcherEvent::Line` now carries `ansi`+`plain` (colors for the web log; `plain` stays the parser seam). Web: axum + tokio on **127.0.0.1** with a per-run token (`x-faz-token` header; `?token=` for the WS and the page link) since the API writes source files; snapshot JSON with markdown rendered server-side (pulldown-cmark, raw HTML demoted to text — XSS); WS pushes snapshot-on-generation + incremental log lines (ansi-to-html); mutations address threads by `{file,line,kind,assignee}` → 409 on drift (on-disk marker validation stays the last guard); complete gated to owner/assignee, confirm client-side; SIGINT+SIGTERM → `stop_watcher()` (Arc'd engine has no reliable Drop at exit). Building pane on the web is a **log, not a terminal** (user decision — vt100 grid stays TUI-only; no xterm.js, no vendored JS). SPA = SolidJS + vite + **pnpm** (user choice) in `web/`, built via `pnpm.fetchDeps`, served at *runtime* through `FAZ_WEB_DIST` baked by wrapProgram (the FAZ_MANIFEST pattern; rust-embed rejected — SPA edits re-wrap, never recompile, and `cargo test` needs no assets). Dev loop: `faz web --port 7343` + `pnpm dev` (vite proxies /api,/ws). ci/pipeline.sh gained a web smoke (401 w/o token, state lists thread, reply writes XCR, complete deletes). |
| 2026-07-04 | Claude CR skill shipped as a Nix artifact (concrete file `skill/SKILL.md`, `gh/`-style — real markdown, editable/lintable). `lib.fazSkill` (writeText) + `lib.installClaudeSkill` (shellHook from `skill/install.sh`, `@skill@` spliced): materializes `.claude/skills/faz-cr/SKILL.md` (install-if-missing, warn-on-drift, never clobber) AND appends `.claude/skills/faz-cr/` to `.fazignore` (the skill demonstrates markers — same pollution problem as README/DEMO; trailing-newline-safe append). Scope (user decision): the agent **participates** — reads CRs addressed to it, replies with XCR, authors correct CRs — but **never** completes/deletes a thread (deletes source; a human's call) and **never** runs `faz status` to police the gate. `lib.installFaz = installGithubActions + installClaudeSkill` = one hook for everything; granular hooks kept. `skill/` added to faz's own `.fazignore`. |
| 2026-12-30 | CR language replaced by **crs** (user decision: faz's dialect was subtly wrong). XCR = addressed state instead of a reply line; discussions live inside one comment; `CR a:` unassigned instead of self-assigned; `CR-later` → `CR-someday`; reply pings dropped; comments that don't parse block and are listed under Problems (replaces orphan XCRs); `(* *)` and end-of-line comments now found. Bridge executable over the crs libraries rather than the CLI (no editing, tracked files only) or a Rust port (another dialect to drift). `faz status --json`: `orphans` → `xcr` + `invalid`. |
