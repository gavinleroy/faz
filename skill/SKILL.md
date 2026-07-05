---
name: faz-cr
description: Read, answer, and write Faz code-review comments (CR / XCR markers living in source comments). Use whenever a repo uses Faz — you see `// CR <name>:` style tags, a `faz` command, a `.faz` dir, or FAZ_MANIFEST — or you're asked to address code review in such a repo.
---

# Faz code review (CR comments)

Faz keeps code review *inside the code*, as tagged comments. The comment **is** the
review item — Faz only renders what the comments say, nothing lives in a database, and
resolving a discussion means deleting it from the source. In a Faz repo you both **answer**
review comments addressed to you and **write** new ones.

Faz finds these markers in any comment syntax (`//`, `#`, `%`, `--`, `;`, `/* */`,
`<!-- -->`, …), in every non-ignored text file — code and prose alike.

## The markers

```text
// CR alice for bob: the retry loop never backs off
// XCR bob: good catch — fixed, added exponential backoff. re-check?
// XCR alice: verified, thanks.
```

- **`CR <author>: <text>`** — a tracked note-to-self; the writer names *themselves*, so
  author and assignee are the same person (a replacement for `TODO`). Putting someone
  else's name here is **misuse** — to hand work off, use the `for` form below.
- **`CR <author> for <assignee>: <text>`** — `<author>` raised it, `<assignee>` must
  address it. The review form.
- **`CR-soon …`** — a non-blocking "soon" task (lower priority; never blocks a merge).
- **`CR-later …`** — ideas / future work (lowest tier; blocks nothing).
- **`XCR <user>: <text>`** — a reply, written on the comment line *directly below* the
  `CR` (or the previous reply).
- **`XCR <user> for <target>: <text>`** — a reply that also **pings** `<target>`, pulling
  them into the thread.

A thread = one `CR` plus the `XCR`s and continuation lines *immediately* under it. Comment
text is **markdown** (inline code, bold, lists, code blocks all render).

## What's addressed to you

Your handle is your identity in this repo (`faz whoami` prints it; operators often address
their agent as `claude`). A thread concerns you when your handle appears in it as the
**assignee** (`CR x for you:`), the **author** (`CR you:` / `CR you for x:`), or a **ping**
(`XCR someone for you:`). Those are the ones to act on.

## Answering a review comment

1. **Fix the code** the `CR` asks about.
2. **Reply with an `XCR`** so the author knows. Write it on the comment line **directly
   below the thread's last line**, in the **same comment leader** the thread uses (`/* */`
   and `<!-- -->` also need their closers). No blank or code line in between — an `XCR`
   separated from its thread is flagged by Faz as a *bug*, not attached as a reply.

```rust
// CR alice for claude: this off-by-one drops the last row
// XCR claude: fixed — loop bound was `<`, now `<=`. re-check?
```

If you can't or won't make the change, still reply with an `XCR` explaining why (add
`for <author>` to ping them) rather than leaving it silent.

## Writing a new CR

Name **yourself** as the author. To flag something for someone else, use the `for` form:

```python
# CR claude for gavin: this assumes UTC — should it honor $TZ?
```

Use `CR-soon` for non-blocking follow-ups and `CR-later` for ideas.

## Hard rules — do not break these

- **Never delete or "resolve" a CR/XCR thread.** Completing a discussion deletes real
  source lines and is a *human* decision (the owner or assignee, in the Faz TUI). Your job
  is to fix and reply — never to close the thread.
- **Never strip CR comments to make a build, CI, or `faz status` go green.** `CR`s
  blocking `main` is the entire point; deleting them to pass defeats it. Leave the gate to
  CI and humans — you don't need to run `faz status`.
- **Don't strand a CR from its thread.** Faz matches a thread by its marker line; when you
  edit code near a `CR`, keep the marker and its `XCR`s contiguous.
- **Keep the thread's comment style.** Reply in the same leader (`//`, `#`, …) the thread
  already uses; don't convert one to another.
