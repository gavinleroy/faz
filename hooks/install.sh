# Faz shellHook: plant the pre-commit gate into .git/hooks/.
# Not standalone — the flake substitutes @hook@ with the store path of
# the tracked hooks/pre-commit source. Same install-if-missing /
# warn-on-drift / never-clobber pattern as gh/install.sh: a locally-edited
# copy is preserved, and re-entries are silent.

faz_install_precommit() {
  # No .git = not a clone; nothing to hook.
  [ -d .git ] || return 0
  dest=.git/hooks/pre-commit
  if [ ! -e "$dest" ]; then
    install -m 755 @hook@ "$dest"
    echo "faz: installed $dest — runs on every commit"
  elif ! cmp -s @hook@ "$dest"; then
    echo "faz: note — $dest differs from this faz version's template"
  fi
}

faz_install_precommit
unset -f faz_install_precommit
