#!/usr/bin/env bash
# The consumer pipeline test: everything a project touching faz goes
# through, in order. A scratch flake takes faz as an input, mkFazShell
# builds the dev shell, entering it materializes the GitHub enforcement
# files, `faz status` gates on CRs, and the ruleset auto-apply hook runs
# against a stubbed gh. Runs locally too: ci/pipeline.sh from anywhere.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shallow=1: actions/checkout makes a shallow clone, which Nix otherwise
# refuses to lock ("'revCount' is not available").
FAZ_URL="${FAZ_URL:-git+file://$ROOT?shallow=1}"
SYS="$(nix eval --impure --raw --expr builtins.currentSystem)"
WORK="$(mktemp -d)"
trap '[ -n "${web_pid:-}" ] && kill "$web_pid" 2>/dev/null; rm -rf "$WORK"' EXIT

step() { echo; echo "--- $*"; }
die()  { echo "FAIL: $*" >&2; exit 1; }

# --- a consumer project on mkFazShell ---------------------------------------
step "consumer project: flake with faz input"
proj="$WORK/proj"
mkdir -p "$proj"
cd "$proj"
cat > flake.nix <<EOF
{
  inputs.faz.url = "$FAZ_URL";
  outputs = { self, faz }: {
    devShells.$SYS.default = faz.lib.$SYS.mkFazShell {
      name = "pipeline-test";
      watcher = "sleep infinity";
      shellHook = faz.lib.$SYS.installGithubActions;
    };
  };
}
EOF
git init -q .
git add flake.nix

step "first shell entry materializes the GitHub files"
out="$(nix develop -c true 2>&1 | grep '^faz:')" || die "no faz output on first entry"
[ "$(grep -c 'installed' <<<"$out")" = 3 ] || die "expected 3 installs, got: $out"
for f in .github/workflows/faz-review-bot.yml .github/workflows/faz-gate.yml .github/faz-ruleset.json; do
  [ -e "$f" ] || die "$f was not materialized"
done
jq -e .name .github/faz-ruleset.json > /dev/null || die "ruleset json is invalid"

step "second entry is silent"
out="$(nix develop -c true 2>&1 | grep '^faz:' || true)"
[ -z "$out" ] || die "expected silence, got: $out"

step "identity"
who="$(FAZ_USER=ci nix develop -c faz whoami)"
[ "$who" = "ci (from FAZ_USER)" ] || die "whoami said: $who"

step "gate: clean project passes"
nix develop -c faz status || die "status must exit 0 with no CRs"

step "gate: an open CR blocks, and is attributed"
cat > notes.rs <<'EOF'
// CR alice for bob: pipeline gate check
fn main() {}
EOF
if nix develop -c faz status > status.out 2>&1; then
  die "status must exit 1 with an open CR"
fi
grep -q '  bob: 1' status.out || die "status should name bob: $(cat status.out)"
nix develop -c faz status --json > status.json || true
jq -e '.cr == 1 and .invalid == 0 and .actions.bob == 1' status.json > /dev/null \
  || die "unexpected json: $(cat status.json)"

step "gate: an addressed CR (XCR) still blocks, on its reporter"
printf '// X%s alice for bob: pipeline gate check\nfn main() {}\n' CR > notes.rs
nix develop -c faz status --json > status.json || true
jq -e '.xcr == 1 and .actions == {alice: 1}' status.json > /dev/null \
  || die "unexpected json: $(cat status.json)"

step "gate: a CR crs can't parse blocks and says why"
printf '// %s-later alice: old tier\nfn main() {}\n' CR > notes.rs
if nix develop -c faz status > status.out 2>&1; then die "an invalid CR must block"; fi
grep -q 'notes.rs:1: .*CR-someday' status.out || die "should explain: $(cat status.out)"

step "gate: a broken parser fails the gate"
if FAZ_CRS=/nonexistent nix develop -c faz status > status.out 2>&1; then
  die "status must not pass when it cannot parse"
fi

step "gate: resolving the CR unblocks"
rm notes.rs
nix develop -c faz status || die "status must exit 0 once the CR is gone"

# --- faz web: serve, authenticate, reply, complete ---------------------------
step "web: server comes up and prints its token URL"
cat > notes.rs <<'EOF'
// CR alice for ci: web smoke
fn main() {}
EOF
FAZ_USER=ci FAZ_NO_OPEN=1 nix develop -c faz web > web.out 2>&1 &
web_pid=$!
for _ in $(seq 100); do grep -q '^faz web: http' web.out && break; sleep 0.2; done
url="$(grep -m1 '^faz web: http' web.out | awk '{print $3}')" || true
[ -n "$url" ] || die "no web URL printed: $(cat web.out)"
base="${url%%/\?*}"
token="${url#*token=}"

step "web: unauthenticated requests are rejected"
code="$(curl -s -o /dev/null -w '%{http_code}' "$base/api/state")"
[ "$code" = 401 ] || die "expected 401 without token, got $code"

step "web: state lists the CR"
curl -fsS -H "x-faz-token: $token" "$base/api/state" > state.json || die "state failed"
jq -e '[.groups[].entries[]] | any(.type == "thread" and .recipient == "ci")' state.json \
  > /dev/null || die "state should contain ci's thread: $(cat state.json)"
jq -e '.identity.name == "ci"' state.json > /dev/null || die "identity should be ci"

# Mutations name the CR by file, line, and digest; every edit changes the digest.
thread_key() {
  curl -fsS -H "x-faz-token: $token" "$base/api/state" \
    | jq -c '[.groups[].entries[]][0] | {file, line, digest}'
}

step "web: reply continues the discussion inside the comment"
curl -fsS -X POST -H "x-faz-token: $token" -H 'content-type: application/json' \
  -d "$(thread_key | jq -c '. + {text: "ack from the web"}')" \
  "$base/api/reply" || die "reply failed"
grep -q '^// ci: ack from the web' notes.rs || die "reply not written: $(cat notes.rs)"

step "web: toggle marks the CR as addressed"
curl -fsS -X POST -H "x-faz-token: $token" -H 'content-type: application/json' \
  -d "$(thread_key)" "$base/api/toggle" || die "toggle failed"
grep -q '^// XCR alice for ci: web smoke' notes.rs || die "not an XCR: $(cat notes.rs)"

step "web: complete deletes the discussion"
curl -fsS -X POST -H "x-faz-token: $token" -H 'content-type: application/json' \
  -d "$(thread_key)" \
  "$base/api/complete" || die "complete failed"
grep -q 'alice' notes.rs && die "thread not removed: $(cat notes.rs)"
grep -q 'fn main' notes.rs || die "code around the thread must survive"

kill "$web_pid" && wait "$web_pid" 2>/dev/null
web_pid=
rm notes.rs

# --- faz review start / end (branch cut, commit, push, PR) -------------------
# A scratch project with a bare remote so `git push` actually lands
# somewhere we can inspect; `gh` is stubbed via FAZ_GH so PR creation is
# recorded, not attempted.
step "faz review: scratch project with bare remote + stub gh"
# A separate consumer flake WITHOUT the installGithubActions shellHook:
# entering the devShell must not materialize .github/*, since the review
# test relies on the reviewer's working tree staying clean until they
# actually add a CR.
proj_review="$WORK/proj-review"
mkdir "$proj_review"
cd "$proj_review"
cat > flake.nix <<EOF
{
  inputs.faz.url = "$FAZ_URL";
  outputs = { self, faz }: {
    devShells.$SYS.default = faz.lib.$SYS.mkFazShell {
      name = "review-test";
      watcher = "sleep infinity";
    };
  };
}
EOF
git init -q . && git add flake.nix

review_root="$WORK/review"
bare_remote="$WORK/bare.git"
mkdir "$review_root"
git init -q --bare "$bare_remote"
cd "$review_root"
git init -q -b main .
git -c user.email=t@t -c user.name=t commit --allow-empty -qm init
git remote add origin "$bare_remote"
head_hash="$(git rev-parse --short HEAD)"
review_branch="review-carol-$head_hash"

cat > "$WORK/gh-review" <<'EOF'
#!/usr/bin/env bash
echo "$*" >> "$STUB_LOG"
if [ "$1 $2" = "pr create" ]; then
  [ "${STUB_GH_OK:-1}" = 1 ] || { echo "stub: pr create refused" >&2; exit 1; }
  echo "https://github.com/stub/repo/pull/1"
fi
EOF
chmod +x "$WORK/gh-review"
export STUB_LOG="$WORK/gh-review.log"
: > "$STUB_LOG"

# Local git identity must be set for `faz review end`'s commit step to work.
git config user.email 'carol@ci' && git config user.name 'carol'

step "faz review start: cuts branch + records base + start hash"
FAZ_USER=carol nix develop "$proj_review" -c faz review start > "$WORK/start.out" 2>&1 \
  || die "start failed: $(cat "$WORK/start.out")"
[ "$(git rev-parse --abbrev-ref HEAD)" = "$review_branch" ] \
  || die "on wrong branch: $(git rev-parse --abbrev-ref HEAD)"
[ "$(git config branch.$review_branch.faz-review-base)" = "main" ] \
  || die "base config not written"
[ "$(git config branch.$review_branch.faz-review-start)" = "$head_hash" ] \
  || die "start-hash config not written"

step "faz review start: refuses on same hash"
if FAZ_USER=carol nix develop "$proj_review" -c faz review start > "$WORK/start2.out" 2>&1; then
  die "duplicate start must fail"
fi
grep -q 'already exists' "$WORK/start2.out" \
  || die "expected already-exists: $(cat "$WORK/start2.out")"

step "faz review end: empty review refused (no CR added)"
if FAZ_USER=carol nix develop "$proj_review" -c faz review end > "$WORK/empty.out" 2>&1; then
  die "empty end must fail"
fi
grep -q 'no review comments' "$WORK/empty.out" \
  || die "expected no-review msg: $(cat "$WORK/empty.out")"

step "faz review end: happy path (commit + push + gh + switch back)"
printf '// %s carol: verify the review workflow\nfn main() {}\n' CR > notes.rs
FAZ_GH="$WORK/gh-review" FAZ_USER=carol nix develop "$proj_review" -c faz review end \
  > "$WORK/end.out" 2>&1 || die "happy end failed: $(cat "$WORK/end.out")"
grep -q "pushed \`$review_branch\`" "$WORK/end.out" || die "should have pushed"
grep -q 'opened PR' "$WORK/end.out" || die "should have opened PR"
grep -q "^pr create --head $review_branch" "$STUB_LOG" \
  || die "gh not called with expected args: $(cat $STUB_LOG)"
git --git-dir="$bare_remote" rev-parse --verify "$review_branch" > /dev/null \
  || die "branch not on bare remote"
[ "$(git rev-parse --abbrev-ref HEAD)" = main ] || die "did not switch back to main"

step "faz review end: gh failure keeps the push, exits 1, prints manual command"
: > "$STUB_LOG"
git switch -q "$review_branch"
printf 'another\n' >> notes.rs
STUB_GH_OK=0 FAZ_GH="$WORK/gh-review" FAZ_USER=carol nix develop "$proj_review" -c faz review end \
  > "$WORK/gh_fail.out" 2>&1 && die "gh-refusal end must exit 1"
grep -q 'pushed' "$WORK/gh_fail.out" || die "push should have happened before gh failed"
grep -qE 'gh pr create --head' "$WORK/gh_fail.out" || die "should print manual command"

step "faz review end: rejects non-review branches"
git switch -q main
if FAZ_USER=carol nix develop "$proj_review" -c faz review end > "$WORK/wrong.out" 2>&1; then
  die "end on main must fail"
fi
grep -q 'not a review branch' "$WORK/wrong.out" \
  || die "expected wrong-branch msg: $(cat "$WORK/wrong.out")"

unset FAZ_GH STUB_LOG STUB_GH_OK
cd "$proj"

# --- the ruleset auto-apply hook, against a stubbed gh ----------------------
step "ruleset auto-apply"
nix eval "$FAZ_URL#lib.$SYS.installGithubActions" --raw > "$WORK/hook.sh"
nix build --no-link "$FAZ_URL#lib.$SYS.reviewBotWorkflow" \
  "$FAZ_URL#lib.$SYS.fazGateWorkflow" "$FAZ_URL#lib.$SYS.fazRuleset"

cat > "$WORK/gh" <<'EOF'
#!/usr/bin/env bash
echo "$*" >> "$STUB_LOG"
case "$1 ${2:-}" in
  "auth token") echo tok ;;
  "repo view")  echo stub/repo ;;
  "api "*)
    if [[ "$*" == *"--method POST"* ]]; then
      [ "${STUB_POST_OK:-1}" = 1 ] || exit 1
    fi ;;
  *) exit 64 ;;
esac
EOF
chmod +x "$WORK/gh"
export FAZ_GH="$WORK/gh" STUB_LOG="$WORK/gh.log"

apply="$WORK/apply"
mkdir "$apply"
cd "$apply"
git init -q .
bash "$WORK/hook.sh" > out.txt 2>&1
grep -q 'branch ruleset applied to stub/repo' out.txt || die "hook should apply: $(cat out.txt)"
[ -e .git/faz-ruleset-applied ] || die "success must be stamped"

: > "$STUB_LOG"
bash "$WORK/hook.sh" > out.txt 2>&1
[ -s "$STUB_LOG" ] && die "stamped clone must make no gh calls"
[ -s out.txt ] && die "stamped clone must be silent: $(cat out.txt)"

rm .git/faz-ruleset-applied
STUB_POST_OK=0 bash "$WORK/hook.sh" > out.txt 2>&1
grep -q 'by hand:' out.txt || die "refusal should print the manual command: $(cat out.txt)"
[ -e .git/faz-ruleset-applied ] && die "refusal must not stamp"

echo
echo "pipeline OK"
