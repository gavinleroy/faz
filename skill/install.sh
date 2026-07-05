# Faz shellHook: materialize the Claude skill that teaches the CR system,
# then make sure faz's own scanner ignores it (the skill spells out the CR
# syntax, so its example markers are not real review items). Not standalone —
# the flake substitutes @skill@ with the store path of the SKILL.md template.

# Install if absent; never clobber an edited copy (warn on drift instead).
faz_install_skill() {
  dest=.claude/skills/faz-cr/SKILL.md
  if [ ! -e "$dest" ]; then
    mkdir -p "$(dirname "$dest")"
    install -m 644 @skill@ "$dest"
    echo "faz: installed $dest — commit it"
  elif ! cmp -s @skill@ "$dest"; then
    echo "faz: note — $dest differs from this faz version's skill"
  fi
}

# Exclude the skill from review scanning, exactly as README/DEMO are — its
# example markers must not show up in the panel or block `faz status`.
faz_ignore_skill() {
  pat=.claude/skills/faz-cr/
  if [ ! -e .fazignore ] || ! grep -qxF "$pat" .fazignore; then
    # Keep a clean line break even if .fazignore lacks a trailing newline.
    if [ -s .fazignore ] && [ -n "$(tail -c1 .fazignore)" ]; then echo >> .fazignore; fi
    printf '%s\n' "$pat" >> .fazignore
    echo "faz: added $pat to .fazignore — commit it"
  fi
}

faz_install_skill
faz_ignore_skill
unset -f faz_install_skill faz_ignore_skill
