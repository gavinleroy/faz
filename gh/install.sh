# Faz shellHook: materialize the GitHub enforcement files into the repo,
# then apply the branch ruleset to GitHub itself. Not standalone — the
# flake substitutes every at-sign placeholder below: the pinned git and gh
# binaries, the store paths of the three templates, and the shell-escaped
# "name" field read from faz-ruleset.json.

# Install a template if absent; never clobber an edited copy (warn instead).
faz_install() {
  if [ ! -e "$2" ]; then
    mkdir -p "$(dirname "$2")"
    install -m 644 "$1" "$2"
    echo "faz: installed $2 — commit it"
    return 0
  elif ! cmp -s "$1" "$2"; then
    echo "faz: note — $2 differs from this faz version's template"
  fi
  return 1
}

# Retry on every entry, silently skipping whatever is missing today (a git
# repo, a gh login, a GitHub remote); the first entry that *can* apply the
# ruleset does. Success is stamped per-clone, making later entries free.
# A refusal (usually: not an admin) prints the manual command and retries.
faz_apply_ruleset() {
  gitdir="$(@git@ rev-parse --git-dir 2>/dev/null)" || return 0
  [ -e "$gitdir/faz-ruleset-applied" ] && return 0
  : "${FAZ_GH:=@gh@}"
  "$FAZ_GH" auth token >/dev/null 2>&1 || return 0
  repo="$("$FAZ_GH" repo view --json nameWithOwner --jq .nameWithOwner 2>/dev/null)" || return 0
  [ -n "$repo" ] || return 0
  if "$FAZ_GH" api "repos/$repo/rulesets" --jq '.[].name' 2>/dev/null \
      | grep -qxF @rulesetName@; then
    touch "$gitdir/faz-ruleset-applied"
  elif "$FAZ_GH" api "repos/$repo/rulesets" --method POST \
      --input .github/faz-ruleset.json >/dev/null 2>&1; then
    echo "faz: branch ruleset applied to $repo — the default branch now only takes PRs with faz-gate green"
    touch "$gitdir/faz-ruleset-applied"
  else
    echo "faz: couldn't apply the branch ruleset to $repo (usually: not an admin); by hand:"
    echo "       gh api repos/{owner}/{repo}/rulesets --method POST --input .github/faz-ruleset.json"
  fi
}

faz_install @reviewBot@ .github/workflows/faz-review-bot.yml || true
faz_install @gate@ .github/workflows/faz-gate.yml || true
faz_install @ruleset@ .github/faz-ruleset.json || true
faz_apply_ruleset
unset -f faz_install faz_apply_ruleset
