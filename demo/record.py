"""Regenerate the faz demo: drives a scripted session over a PTY and writes
an asciinema v2 cast plus screenshot timestamps.

    cargo build
    python3 demo/record.py
    nix shell nixpkgs#asciinema-agg nixpkgs#ffmpeg -c sh -c '
      agg --font-size 16 --fps-cap 15 demo/demo.cast demo/demo.gif
      ffmpeg -y -i demo/demo.gif -movflags faststart -pix_fmt yuv420p \
        -vf "scale=trunc(iw/2)*2:trunc(ih/2)*2" demo/demo.mp4'

Stills: seek demo/demo.mp4 near the timestamps in demo/marks.json (the GIF
timeline stretches slightly; scale by mp4_duration/cast_duration).
"""
import os, pty, select, time, fcntl, termios, struct, json, shutil, sys

demo = os.path.dirname(os.path.abspath(__file__))
repo = os.path.dirname(demo)
faz_bin = os.environ.get("FAZ_BIN", os.path.join(repo, "target", "debug", "faz"))
work = os.path.join(demo, ".work")
proj = os.path.join(work, "demoproj")
COLS, ROWS = 100, 32

# --- fixtures ---------------------------------------------------------------
shutil.rmtree(work, ignore_errors=True)
os.makedirs(os.path.join(proj, "src"))
# Anchor faz's root discovery here: without this, faz walks up to the faz
# repo's own .git and scans (and edits!) the whole repo — including this
# file's fixture strings. Ask me how I know.
os.makedirs(os.path.join(proj, ".git"))

PARSER_RS = '''pub fn parse(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    for chunk in input.split_whitespace() {
        tokens.push(Token::from(chunk));
    }
    tokens
}

// CR alice for gavinleroy: the tokenizer mishandles **escaped** quotes inside
//   string literals — `"say \\"hi\\""` splits at the inner quote.
// XCR gavinleroy: good catch — fixed in `unescape()`, can you re-check?
// XCR alice: verified, works now. one nit: add a test for `\\n` while
//   you're in there.
pub fn unescape(raw: &str) -> String {
    raw.replace("\\\\\\"", "\\"")
}

// CR gavinleroy: remove the legacy `--compat` flag before 1.0
pub fn compat_mode() -> bool {
    std::env::var("COMPAT").is_ok()
}
'''

LIB_RS = '''mod parser;

// CR bob: consider caching parse results between runs
// XCR bob for gavinleroy: gavin, does caching conflict with the
//   auto-rescan design? you know that code best.
pub fn process(input: &str) -> usize {
    parser::parse(input).len()
}

// CR-soon alice: benchmark against serde_json before we brag in the README
pub fn bench_hook() {}

// CR-later bob: someday support YAML frontmatter too
pub struct Config;

// XCR carol: lost reply — where did the CR above me go?
pub fn tail() {}
'''

WATCHER_SH = '''#!/bin/sh
n=0
while true; do
  n=$((n+1))
  printf '\\033[2J\\033[H'
  printf '\\033[1m[Running]\\033[0m cargo check (run %d)\\n' "$n"
  printf '   \\033[32mCompiling\\033[0m demo v0.1.0 (/demo)\\n'
  sleep 0.6
  printf '\\033[33mwarning\\033[0m: unused variable: `tokens`\\n'
  printf '  --> src/parser.rs:2:13\\n'
  printf '   \\033[32mFinished\\033[0m dev profile in 0.4%ds\\n' "$n"
  sleep 2.5
done
'''

open(os.path.join(proj, "src", "parser.rs"), "w").write(PARSER_RS)
open(os.path.join(proj, "src", "lib.rs"), "w").write(LIB_RS)
watcher = os.path.join(work, "fake-cargo-watch.sh")
open(watcher, "w").write(WATCHER_SH)
os.chmod(watcher, 0o755)
manifest = os.path.join(work, "manifest.json")
json.dump({"schemaVersion": 1, "name": "demo-project",
           "watcher": {"exec": watcher}}, open(manifest, "w"))

# --- the session ------------------------------------------------------------
env = dict(os.environ, FAZ_USER="gavinleroy", TERM="xterm-256color",
           FAZ_MANIFEST=manifest, XDG_CONFIG_HOME=os.path.join(work, "cfg"))
env.pop("FAZ_THEME", None)

pid, fd = pty.fork()
if pid == 0:
    os.chdir(proj)
    os.execve(faz_bin, ["faz"], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))

def typed(s, dt=0.07):
    return [(dt, ch.encode()) for ch in s]

DOWN, RIGHT, ESC, ALT_ENTER = b"\x1b[B", b"\x1b[C", b"\x1b", b"\x1b\r"

script = [
    (2.5, "shot-list"),
    (1.0, DOWN),
    (2.0, "shot-chat"),
    (0.8, b"r"),
]
script += typed("Done — test for `\\n` added in **a1b2c3**. Closing this.")
script += [
    (1.2, "shot-compose"),
    (0.6, ALT_ENTER),
    (1.8, "shot-sent"),
    (0.8, b"x"),
    (2.2, "shot-context"),
    (0.6, b"\x1b[5~"),
    (1.4, ESC),
    (0.8, DOWN),
    (1.0, b"c"),
    (1.6, "shot-confirm"),
    (0.4, b"c"),
    (1.8, "shot-completed"),
    (0.8, b"t"),
    (1.4, "shot-picker"),
    (0.6, DOWN),
    (1.2, DOWN),
    (1.4, ESC),
    (0.8, RIGHT),
    (2.8, "shot-building"),
    (0.4, "edit-file"),
    (2.5, "shot-rescan"),
    (1.0, RIGHT),
    (2.2, b"q"),
]

events, marks = [], {}
start = time.time()
step = 0
next_at = start + script[0][0]
da_done = False
buf_all = b""

while True:
    r, _, _ = select.select([fd], [], [], 0.02)
    now = time.time()
    if r:
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        buf_all += chunk
        events.append((now - start, chunk))
        if not da_done and b"\x1b[c" in buf_all:
            os.write(fd, b"\x1b[?1;2c")
            da_done = True
    if step < len(script) and now >= next_at:
        action = script[step][1]
        if isinstance(action, str):
            if action == "edit-file":
                with open(os.path.join(proj, "src", "lib.rs"), "a") as f:
                    f.write("\n// CR gavinleroy: NEW — document the demo flow in DEMO.md\n")
            else:
                marks[action] = now - start
        else:
            os.write(fd, action)
        step += 1
        if step < len(script):
            next_at = now + script[step][0]
    if step >= len(script) and now - start > sum(d for d, _ in script) + 4:
        break

try:
    os.waitpid(pid, os.WNOHANG)
except ChildProcessError:
    pass
os.close(fd)

with open(os.path.join(demo, "demo.cast"), "w") as f:
    f.write(json.dumps({"version": 2, "width": COLS, "height": ROWS,
                        "timestamp": 0,
                        "env": {"TERM": "xterm-256color", "SHELL": "/bin/sh"}}) + "\n")
    for t, data in events:
        f.write(json.dumps([round(t, 4), "o", data.decode("utf-8", "replace")]) + "\n")
json.dump(marks, open(os.path.join(demo, "marks.json"), "w"), indent=1)
print("cast:", len(events), "events,", round(events[-1][0], 1) if events else 0, "seconds")
