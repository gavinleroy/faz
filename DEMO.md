# Faz demo — the CR system and the Discussions panel

![animated demo](demo/demo.gif)

*(41-second tour; also available as [demo/demo.mp4](demo/demo.mp4) and the raw
[asciinema cast](demo/demo.cast). Everything below is a real frame from that
session — faz driving a small Rust project, identity `gavinleroy`.)*

## 1. The CR system: code review that lives in the code

Faz doesn't have a database, a web UI, or a sync protocol. A code review is
**comments in your source files**, and faz merely renders them. The full
syntax:

```rust
// CR alice: fix this bound check                  ← alice wrote it; alice will address it
// CR alice for bob: please double-check my math   ← alice raised it, bob must address it
// CR-soon carol: extract this into a helper       ← lower urgency, doesn't block
// CR-later dave: someday, YAML support            ← lowest tier: ideas, future work
```

**Replies** are `XCR` comments on the lines *directly below* a CR, in the same
comment style. A reply can *ping* someone with the `for` clause, pulling them
into the discussion:

```rust
// CR bob: consider caching parse results between runs
// XCR bob for gavinleroy: gavin, does caching conflict with
//   the auto-rescan design? you know that code best.
```

Rules faz enforces by rendering (never by blocking):

- A thread is one CR plus the XCRs and continuation lines contiguously under
  it. Comment text is **markdown** — line structure is preserved, prose flows.
- An XCR with a blank line or code above it is a **bug** — faz refuses to
  guess where it belongs and flags it under *Problems* instead.
- The writer always names themselves: `CR alice:` means alice is both author
  and assignee (a tracked note-to-self); handing work to someone else is
  always the two-name form. Identity: `FAZ_USER` > `git config github.user` >
  the gh CLI login > `git config user.name` — never `$USER`; check yours
  with `faz whoami`.

## 2. The Discussions panel

Launch `faz` inside a project shell built with `mkFazShell`. It opens on
Discussions: one list, grouped by *who needs to act*.

![the grouped list](demo/01-list.png)

Top to bottom: **Problems** (carol's orphaned XCR, in red), then one group per
*assignee* — yours first, labeled `gavinleroy (you)`, the rest alphabetically —
always ordered `CR` → `CR-soon` → `CR-later` within a group. Warning-colored
`●` dots mark every thread that concerns you and follow it into other groups
(bob's caching thread carries a dot because his reply pinged gavinleroy). The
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
into the code. The reply is written into the source file as a proper `XCR`
comment, and the chat updates:

![the sent reply, written back into the source](demo/03-sent.png)

That bubble now exists as `// XCR gavinleroy: Done — test for`\n`added…`
in `src/parser.rs` — grep for it, it's just a comment.

### Seeing the code a discussion is about

`x` opens a read-only context view of the file, centered on the discussion.
Every thread's comment lines are *collapsed* — the one you're reading becomes
the unmissable warning-colored band, other discussions are muted 💬 markers,
and the line-number gaps (…8, 💬, 15…) show exactly where they live. Editing
stays `$EDITOR`'s job (`e` or Enter jumps there, at the right line).

![the context view](demo/04-context.png)

### Completing a discussion

`c` (twice — it deletes source lines, so it asks) removes the whole thread
from the code: marker, continuations, replies. Only the thread's owner or
assignee may complete it. After completing the `--compat` thread, the list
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
