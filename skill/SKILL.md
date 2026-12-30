---
name: faz-cr
description: Read, answer, and write Faz code-review comments (CR / XCR markers living in source comments). Use whenever a repo uses Faz — you see `// CR <name>:` style tags, a `faz` command, a `.faz` dir, or FAZ_MANIFEST — or you're asked to address code review in such a repo.
---

# Faz code review (CR comments)

Faz keeps code review *inside the code*, as tagged comments. The comment **is** the
review item — Faz only renders what the comments say, nothing lives in a database, and
resolving a discussion means deleting it from the source. In a Faz repo you both **answer**
review comments addressed to you and **write** new ones.

Faz finds these markers in any comment syntax (`//`, `#`, `%`, `--`, `;`, `/* */`, `(* *)`,
`<!-- -->`), in every non-ignored text file — code and prose alike. The syntax is that of
[crs](https://github.com/mbarbin/crs).

## The markers

```text
// CR alice for bob: the retry loop never backs off
```

- **`CR <reporter>: <text>`** — `<reporter>` wrote it; assigned to nobody.
- **`CR <reporter> for <recipient>: <text>`** — `<reporter>` wrote it, `<recipient>` must
  address it. The review form.
- **`CR-soon …`** — a non-blocking "soon" task (lower priority; never blocks a merge).
- **`CR-someday …`** — ideas / future work (lowest tier; blocks nothing). There is no
  `CR-later`.
- **`XCR …`** — the same comment after it has been **addressed**. It is the *reporter's*
  move again: they remove it, or turn it back into a `CR`. An `XCR` is never a separate
  reply line.

The discussion lives **inside the one comment**. Each answer is a new paragraph (a blank
comment line above it) that opens with its author's name:

```text
// XCR alice for bob: the retry loop never backs off
//
// bob: good catch — fixed, added exponential backoff. re-check?
```

Comment text is **markdown** (inline code, bold, lists, code blocks all render).

## What's addressed to you

Your handle is your identity in this repo (`faz whoami` prints it; operators often address
their agent as `claude`). Act on a `CR` whose **recipient** is you (`CR x for you:`), and on
an `XCR` whose **reporter** is you (`XCR you for x:`) — that one was handed back to you.

## Answering a review comment

1. **Fix the code** the `CR` asks about.
2. **Add your answer** as a paragraph at the end of the comment: a blank comment line, then
   `<you>: <text>`, in the **same comment leader**. In a block comment, write it before the
   closing `*/`, `*)` or `-->`.
3. **Change `CR` to `XCR`** in the header. Leave the names alone — the reporter stays the
   reporter.

```rust
// XCR alice for claude: this off-by-one drops the last row
//
// claude: fixed — loop bound was `<`, now `<=`. re-check?
```

If you can't or won't make the change, still add a paragraph explaining why, but leave the
marker as `CR`: it hasn't been addressed.

## Writing a new CR

Name **yourself** as the reporter. To flag something for someone else, use the `for` form:

```python
# CR claude for gavin: this assumes UTC — should it honor $TZ?
```

Use `CR-soon` for non-blocking follow-ups and `CR-someday` for ideas.

## Hard rules — do not break these

- **Never delete a CR/XCR comment.** Completing a discussion deletes real source lines and
  is a *human* decision (the reporter or recipient, in the Faz TUI). Your job is to fix,
  reply, and mark `XCR` — never to remove the comment.
- **Never strip CR comments to make a build, CI, or `faz status` go green.** `CR`s
  blocking `main` is the entire point; deleting them to pass defeats it. Leave the gate to
  CI and humans — you don't need to run `faz status`.
- **Keep a discussion in one piece.** When you edit code near a `CR`, keep its comment
  lines contiguous.
- **Keep the thread's comment style.** Reply in the same leader (`//`, `#`, …) the thread
  already uses; don't convert one to another.
