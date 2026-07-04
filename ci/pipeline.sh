#!/usr/bin/env bash
# The consumer pipeline test: everything a project touching faz goes
# through, in order. A scratch flake takes faz as an input, mkFazShell
# builds the dev shell, entering it materializes the GitHub enforcement
# files, `faz status` gates on CRs, and the ruleset auto-apply hook runs
# against a stubbed gh. Runs locally too: ci/pipeline.sh from anywhere.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FAZ_URL="${FAZ_URL:-git+file://$ROOT}"
SYS="$(nix eval --impure --raw --expr builtins.currentSystem)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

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
jq -e '.cr == 1 and .orphans == 0 and .actions.bob == 1' status.json > /dev/null \
  || die "unexpected json: $(cat status.json)"

step "gate: resolving the CR unblocks"
rm notes.rs
nix develop -c faz status || die "status must exit 0 once the CR is gone"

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
