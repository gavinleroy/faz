# Faz shellHook: plant the pre-commit gate into .git/hooks/.
# Not standalone — the flake substitutes @hook@ with the store path of
# the version-stamped pre-commit template.
#
# Policy: install if missing; clobber-and-log on any drift. The version
# stamp at the top of the file (`# faz-hook-version: <rev>`) exists so
# the log line can report `<old> → <new>` when we know both.

faz_hook_version() {
  awk 'match($0, /faz-hook-version:[[:space:]]+[^[:space:]]+/) {
    m = substr($0, RSTART, RLENGTH); sub(/^faz-hook-version:[[:space:]]+/, "", m); print m; exit
  }' "$1" 2>/dev/null
}

faz_install_precommit() {
  # No .git = not a clone; nothing to hook.
  [ -d .git ] || return 0
  dest=.git/hooks/pre-commit
  new_ver=$(faz_hook_version @hook@)
  new_ver=${new_ver:-unversioned}

  if [ ! -e "$dest" ]; then
    install -m 755 @hook@ "$dest"
    echo "faz: installed $dest ($new_ver) — runs on every commit"
    return
  fi

  # Already exactly this template.
  cmp -s @hook@ "$dest" && return

  cur_ver=$(faz_hook_version "$dest")
  install -m 755 @hook@ "$dest"
  if [ -n "$cur_ver" ]; then
    echo "faz: replaced $dest ($cur_ver → $new_ver)"
  else
    echo "faz: replaced $dest (unversioned → $new_ver)"
  fi
}

faz_install_precommit
unset -f faz_install_precommit faz_hook_version
