# Faz [`/fas/`](https://www.brazilianportuguese.app/en/words/faz)

Is a general purpose build tool and project manager. The goal of Faz is to have an *in code* task workflow and code review.

Faz provides three things:

1. Code review facilities
2. Continuous project building
3. Error panel to show users where their errors are

> :warning: this project was heavily vibe coded. I use it for my own personal code review and paper writing with my advisors. Outside of my basic use case I make no claims of usability. Everything below this line, including the [DEMO](DEMO.md) was generated with Claude.

**See [DEMO.md](DEMO.md) for a visual tour** — the CR system, the Discussions panel, and the Building window, with screenshots and a short video.

## Code Review

Code review is done within project comments. A review item is a `CR` comment; faz finds them in any comment syntax (`//`, `#`, `%`, `--`, `;`, `/* */`, `<!-- -->`, …) — LaTeX's `%` included, so paper reviews work exactly like code reviews across every non-ignored text file in the project.

```rust
// CR alice: the empty case panics                    ← alice reported it; nobody in particular is asked
// CR alice for bob: double-check the retry logic     ← alice reported it; bob must address it
// CR-soon carol: extract this into a helper          ← not now, but soon
// CR-someday dave: consider YAML support             ← lowest tier: ideas, future work
```

The language is not faz's own: faz parses and edits comments with [**crs**](https://github.com/mbarbin/crs), a descendant of the CR system in Jane Street's [Iron](https://github.com/janestreet/iron). What crs says is a CR, is a CR.

- **`CR <reporter>: <descr>`** — `<reporter>` wrote it; it is assigned to nobody.
- **`CR <reporter> for <recipient>: <descr>`** — `<reporter>` wrote it, `<recipient>` must address it. This is the review form, and a replacement for GitHub discussions; projects may disallow merging (or pushing to `main`) while `CR` comments remain.
- **`CR-soon`** — like a `CR` but not an immediate bug; doesn't block.
- **`CR-someday`** — even lower precedence: feature requests, potential future architectural changes. Blocks nothing.

**An `XCR` is a CR that has been addressed.** The recipient turns `CR` into `XCR`, and it becomes the *reporter's* to act on again: remove the comment, or turn it back into a `CR` to continue. The names in the header never change. The discussion itself lives inside the comment, each answer a paragraph opened by its author's name:

```rust
// XCR alice for bob: the tokenizer mishandles escaped quotes
//
// bob: good catch — fixed in `unescape()`, can you re-check?
```

Further rules:

- A discussion is one comment: one block comment, or consecutive line comments. In line comments a new `CR`/`XCR` line starts the next discussion.
- Comment text is **markdown** — inline code, bold, lists, and code blocks all render in the panel.
- The panel shows a paragraph as someone's message when it opens with the name of a person who appears in some CR header (or yours); anything else stays part of the message above it.
- A comment that looks like a CR but doesn't parse (`CR: fix me`, `CR-later bob: …`) is listed under *Problems* rather than silently ignored.
- Completing a discussion (only the reporter or recipient may) deletes it from the source: the code is the database, so a resolved review leaves nothing behind.

Notably, Faz is not enforcing anything within the code. It is merely *rendering* the information that is present within the code: the Discussions panel groups every discussion by *whose move it is* — your group first, the others alphabetically, `CR`/`XCR` → `CR-soon` → `CR-someday` within each, unassigned ones last — lets you read each discussion as a chat, reply (`r`), mark it addressed or reopen it (`a`), view the surrounding code, and complete — all without leaving the terminal. The panel updates live as files change.

#### Coming from faz's old syntax

Faz used to have its own dialect. In existing comments, change:

| Before | Now |
|---|---|
| `CR-later` | `CR-someday` (the old form is reported as a problem) |
| `XCR bob: done` on its own line, as a reply | `bob: done` as a paragraph inside the comment, and `CR` → `XCR` in the header once it's addressed |
| `XCR bob for carol: …` to ping carol | no equivalent; write a `CR bob for carol:` |
| `CR alice:` assigns alice | assigns nobody; write `CR alice for alice:` for a note to self |

### Reviewing as a Reader

Reviewing needs no writing setup at all. A project *reader* — someone who reviews code but won't author any — runs:

```sh
faz review start     # cuts and checks out review-<username>-<hash>
```

The branch name records who reviewed and which commit (`<hash>` is `HEAD`'s short hash — starting a second review of the same commit is an error, resume the branch instead). Leave `CR` comments — in your editor or through the faz panel — and when you're done:

```sh
faz review end       # commit "review" → push to origin → open the PR → return
```

`end` stages and commits everything as `review`, pushes the branch, opens a pull request via `gh` (titled "Code review by `<username>`"), and switches you back to the branch you started from. An empty review is refused rather than pushed. If `gh` isn't authenticated the branch is still pushed and `end` tells you the one command to finish manually. The wrapped `faz` binary carries `git` and `gh` on its PATH, so none of this depends on the reader's machine setup.

### Who You Are

Faz needs to know your username for three things: grouping the discussions that concern *you* (your own group, the `●` markers, and the attention badge), signing the replies you send from the panel, and deciding whether you may complete a discussion. There is no account and no login — your identity is resolved from the environment, first match wins:

1. **`FAZ_USER`** — the explicit override, for scripts, CI, or when the guesses below are wrong.
2. **`git config github.user`** — the conventional git key for declaring your GitHub username.
3. **The GitHub CLI's logged-in account** — read directly from `gh`'s `hosts.yml` on disk; no network call, no `gh` invocation.
4. **`git config user.name`** — first word only (`"Gavin Leroy"` becomes `gavin`).

The OS login name (`$USER`) is deliberately *not* accepted: an identity must be set explicitly or come from a git configuration, because a machine login silently mismatching your CR handle is worse than no identity at all. Check what faz resolved — and where it came from — with:

```sh
$ faz whoami
gavinleroy (from git config github.user)
```

With no identity at all, faz still renders every discussion (the panel title says so), but nothing is "yours": no attention grouping, and replying or starting reviews is refused with the same guidance `faz whoami` prints.

The GitHub username leads deliberately: it is the name teammates address you by in `CR` tags, so the identity you *write* and the identity you're *matched* by cannot drift apart. Whatever is found is normalized to a single lowercase token, and marker names are compared the same way — `CR GavinLeroy:` and `CR gavinleroy:` are the same person. Usernames may contain letters, digits, dots, hyphens, and underscores (`gavin.leroy`, `mary-jane_2`).

Because identity is per-person, it never belongs in the shared Nix configuration — if the defaults guess wrong, set `FAZ_USER` in your own shell profile, not in the flake.

## Building

Faz continuously builds projects in watch mode. A project declares — in Nix — a resident *watch command* (`cargo watch -x check`, `tsc --watch`, whatever fits) plus the environment it needs; faz runs it under a PTY, renders its output through a terminal emulator (colors and screen-clears behave exactly like your terminal), and supervises it: if the command dies, faz restarts it with backoff. Faz itself is distributed via Nix — see [Fazendo](#fazendo).

## Web Panel

The same system in a browser, for everyone who'd rather not live in a terminal:

```sh
nix develop -c faz web        # prints (and opens) http://127.0.0.1:<port>/?token=…
faz web --port 7343           # fixed port — what the vite dev proxy expects
```

Everything the TUI does is here: discussions grouped by whose move it is with the attention dots and the ●N badge, markdown chat bubbles, replying (⌘⏎/Ctrl⏎ sends), marking addressed, completing (reporter or recipient only, with a confirm), the read-only code context, and the watcher's output — all streaming live over a WebSocket, so the panel follows your editor exactly like the TUI does. It works in manifest-less repos too (review-only), and both frontends drive the same engine underneath.

Two deliberate differences from the TUI:

- **The Building pane is a log, not a terminal.** Lines stream in with their colors (converted server-side), scroll back naturally, and are selectable; screen clears don't clear — that's the web-native idiom for build output. The TUI keeps the faithful vt100 grid.
- **It authenticates.** The server binds `127.0.0.1` only, and every API call must carry the per-run token from the printed URL: the API writes to your source files (replies, completes), so it is never exposed unauthenticated — even locally. `Ctrl-C`/SIGTERM shut the watcher down with the server.

The SPA ships inside the Nix-wrapped `faz` (`FAZ_WEB_DIST`, the same baking pattern as the manifest), and comment markdown is rendered and sanitized server-side.

The SPA is TypeScript (strict), formatted and linted by [Biome](https://biomejs.dev/); `pnpm check` runs both. Entering the dev shell auto-installs a `pre-commit` hook that also runs `cargo fmt --check`, `cargo clippy -D warnings`, and `pnpm check` — no unformatted or untyped code lands. The same gates are `nix flake check` derivations (`fmt`, `clippy`, `web`), so CI catches anyone who bypasses the hook.

## Fazendo

Incorporating Faz into a project is one function call in your flake. `mkFazShell` is a drop-in replacement for `mkShell`: it accepts **all of the same inputs as `mkShell`** — `packages`, `buildInputs`, `nativeBuildInputs`, extra attributes as environment variables, everything — plus exactly one addition: the `watcher` command. The shell's inputs feed the watch command's PATH and environment, and the configured `faz` binary is injected into the shell.

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    faz.url = "github:gavinleroy/faz";
  };

  outputs = { self, nixpkgs, faz }: {
    devShells.aarch64-darwin.default = faz.lib.aarch64-darwin.mkFazShell {
      name = "my-project";
      watcher = "cargo watch -x check";           # the one faz-specific input
      packages = with nixpkgs.legacyPackages.aarch64-darwin; [ cargo rustc cargo-watch ];
      RUST_BACKTRACE = "1";                       # ordinary mkShell env var
    };
  };
}
```

Now hand the shell to *anyone* and tell them to simply run:

```sh
nix develop -c faz
```

Everything — the watch command, its toolchain, faz's version — is pinned by the flake lock; there is no runtime configuration, discovery, or setup. For uses outside a dev shell (`nix run`, CI), the lower-level `buildFazProject { watcher, environment, name }` returns the wrapped `faz` binary directly.

**GitHub enforcement** ships the same way. GitHub only runs workflows committed at `.github/workflows/`, so the "Nix way" is materialization: faz exports a `shellHook` snippet that plants everything the first time anyone enters the shell. `shellHook` is an ordinary `mkShell` argument, so `mkFazShell`'s contract is untouched:

```nix
devShells.${sys}.default = faz.lib.${sys}.mkFazShell {
  name = "my-project";
  watcher = "cargo watch -x check";
  shellHook = faz.lib.${sys}.installGithubActions;
};
```

Three files appear, each with a commit reminder (re-entries are silent; locally edited copies are never overwritten, you get a drift note instead):

- **`.github/workflows/faz-review-bot.yml`** — on `review-*` PRs, everyone `faz status` names is requested as a reviewer (the PR author filtered out; non-collaborators get an @-mention comment instead).
- **`.github/workflows/faz-gate.yml`** — every PR runs `faz status`; open `CR`s, `XCR`s, and invalid CRs are a red X. `CR-soon`/`CR-someday` never block.
- **`.github/faz-ruleset.json`** — workflows can't *prevent* pushes, so direct-push protection is a repository ruleset targeting the default branch (whatever its name): changes must arrive as PRs and `faz-gate` must be green. Nobody applies it by hand: the hook retries on every shell entry and succeeds the first time an entrant has all three of a GitHub remote, a `gh` login, and admin rights — anything missing is skipped silently until next time. Success is stamped per-clone in `.git/`, after which entries make no network calls. If the API refuses (usually: you're not an admin), the hook prints the manual fallback:

```sh
gh api repos/{owner}/{repo}/rulesets --method POST --input .github/faz-ruleset.json
```

The raw templates are also exported (`reviewBotWorkflow`, `fazGateWorkflow`, `fazRuleset`) if you'd rather copy by hand — they live as plain files under [`gh/`](gh/) in the faz repo.

**A Claude skill ships too.** So that an AI agent working in the repo participates in review correctly — reads the `CR`s addressed to it, replies inside the comment and marks it `XCR`, writes new `CR`s with the right syntax, and never resolves a discussion or strips a `CR` to force a green build (both are humans' calls) — faz materializes a Claude Code skill at `.claude/skills/faz-cr/SKILL.md` and adds it to `.fazignore` (its example markers aren't real reviews). It's the same install-if-missing / warn-on-drift / never-clobber treatment as the GitHub files; the raw template is exported as `fazSkill` and lives under [`skill/`](skill/).

```nix
shellHook = faz.lib.${sys}.installClaudeSkill;    # skill only
```

To plant *everything* an adopting repo wants — the GitHub enforcement files, the branch ruleset, and the skill — use the single combined hook (the granular `installGithubActions` / `installClaudeSkill` stay available for composing yourself):

```nix
shellHook = faz.lib.${sys}.installFaz;            # GitHub actions + ruleset + skill
```

Per-person preferences stay out of the shared config: `FAZ_USER` overrides your identity (see [Who You Are](#who-you-are)), and `FAZ_THEME` — or the in-app picker (`t`) — sets the color theme.

## Nice to Haves

**The Faz invariant**: `CR`s should never get committed to `main` — they are resolved during code review. `faz status` is the gate for CI and merge hooks: it exits non-zero while `CR`s, `XCR`s, or comments that don't parse remain, and reports who must act:

```sh
$ faz status
open reviews: 3 (2 CR, 1 XCR, 0 invalid)
  bob: 2
  carol: 1
$ echo $?
1
```

The `<user>: <n>` lines are stable for scripting, and `faz status --json` emits `{"open":3,"cr":2,"xcr":1,"invalid":0,"actions":{"bob":2,"carol":1}}` for bots. An unassigned `CR` blocks without naming anyone. `CR-soon` and `CR-someday` never block and are not reported. Exit code 2 means the check itself failed. Files that merely *document* the syntax (like this README) are excluded from scanning via a `.fazignore` file (gitignore syntax); crs's own `.crs-ignore` files are honored too.

The upstream `crs` command, pinned to the version faz parses with, is `nix run github:gavinleroy/faz#crs`.
