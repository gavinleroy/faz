# Faz demo — the CR system and the Discussions panel

![animated demo](demo/demo.gif)

*(41-second tour; also available as [demo/demo.mp4](demo/demo.mp4) and the raw
[asciinema cast](demo/demo.cast). Everything below is a real frame from that
session — faz driving a small Rust project, identity `gavinleroy`. The
recording predates faz's switch to [crs](https://github.com/mbarbin/crs), so
its comments still show the old syntax; the text below is current.)*

## 1. The CR system: code review that lives in the code

Faz doesn't have a database, a web UI, or a sync protocol. A code review is
**comments in your source files**, and faz merely renders them. The full
syntax:

```rust
// CR alice: fix this bound check                  ← alice reported it; assigned to nobody
// CR alice for bob: please double-check my math   ← alice reported it, bob must address it
// CR-soon carol: extract this into a helper       ← lower urgency, doesn't block
// CR-someday dave: YAML support                   ← lowest tier: ideas, future work
```

**Answers** are paragraphs inside the same comment, opened by their author's
name. Once the recipient has addressed a CR, its marker becomes `XCR`, and it is
the reporter's turn again:

```rust
// XCR bob for gavinleroy: consider caching parse results between runs
//
// gavinleroy: done — keyed on the file's mtime.
```

Rules faz follows (the language is crs's, see the [crs README](https://github.com/mbarbin/crs#readme)):

- A thread is one comment. Its text is **markdown** — line structure is
  preserved, prose flows.
- A comment that looks like a CR but doesn't parse is flagged under *Problems*
  instead of being ignored.
- The writer always names themselves first; handing work to someone is the
  two-name form. Identity: `FAZ_USER` > `git config github.user` > the gh CLI
  login > `git config user.name` — never `$USER`; check yours with `faz whoami`.

## 2. The Discussions panel

Launch `faz` inside a project shell built with `mkFazShell`. It opens on
Discussions: one list, grouped by *who needs to act*.

![the grouped list](demo/01-list.png)

Top to bottom: **Problems** (comments that don't parse, in red), then one group per
person whose move it is — yours first, labeled `gavinleroy (you)`, the rest
alphabetically, unassigned ones last — always ordered `CR`/`XCR` → `CR-soon` →
`CR-someday` within a group. Warning-colored
`●` dots mark every thread that concerns you and follow it into other groups. The
header carries the `●4` attention badge, and the panel title shows who faz
thinks you are.

### Reading a thread

Selecting a thread renders it as a chat: your messages right-aligned, others
left, markdown rendered inside the bubbles — `` `code` `` chips, **bold**,
lists — using the active theme's palette.

![a thread as a chat, reply editor open](demo/02-thread.png)

### Replying without leaving faz

`r` opens a real editor under the chat (cursor keys, soft wrap, multi-line —
plain Enter is a newline). Only a *modified* Enter sends (Shift/Cmd where the
terminal supports it, Alt+Enter everywhere), so a draft can't be fat-fingered
into the code. The reply is written into the source file as a new
paragraph of the comment, and the chat updates:

![the sent reply, written back into the source](demo/03-sent.png)

That bubble now exists as a `// gavinleroy: Done — …` paragraph in
`src/parser.rs` — grep for it, it's just a comment.

`a` marks the CR as addressed (`CR` becomes `XCR`), or reopens it.

### Seeing the code a discussion is about

`x` opens a read-only context view of the file, centered on the discussion.
Every thread's comment lines are *collapsed* — the one you're reading becomes
the unmissable warning-colored band, other discussions are muted 💬 markers,
and the line-number gaps (…8, 💬, 15…) show exactly where they live. Editing
stays `$EDITOR`'s job (`e` or Enter jumps there, at the right line).

![the context view](demo/04-context.png)

### Completing a discussion

`c` (twice — it deletes source lines, so it asks) removes the whole thread
from the code. Only the thread's reporter or recipient may complete it. After completing the `--compat` thread, the list
re-renders and the badge drops to `●3`:

![after completing a thread](demo/06-completed.png)

### Themes

`t` opens the picker — every theme live-previews as you move, Enter persists
to `~/.config/faz/theme`, Esc reverts. Light by default; faz asks the
terminal (OSC 11) and picks a dark default if your terminal is dark.

![theme picker with live preview](demo/05-picker.png)

## 3. The Building window

The other tab streams your project's *watch command* (declared once, in Nix,
via `mkFazShell` / `buildFazProject`) through a real terminal emulator —
screen clears and colors behave exactly like your terminal, so only the
latest build run is on screen. The watcher is supervised: if it dies, faz
restarts it with backoff and narrates the countdown in the title.

![the building pane](demo/07-building.png)

Note the badge reading `●4` again: mid-demo, a new
`// CR gavinleroy: NEW — document the demo flow` was appended to `lib.rs`
*by an external editor* — faz's file watcher rescanned it and bumped the
badge live, while the Building pane had focus. No refresh key exists because
none is needed.
