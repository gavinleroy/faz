{
  description = "Faz — in-code task workflow, code review, and continuous build panel";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        inherit (pkgs) lib;

        faz-unwrapped = pkgs.rustPlatform.buildRustPackage {
          pname = "faz";
          version = "0.1.0";
          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./src
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;
          strictDeps = true;
          meta.mainProgram = "faz";
        };

        # Low-level building block: a `faz` binary with the project's
        # watcher + environment baked in. Prefer mkFazShell below.
        buildFazProject =
          {
            watcher, # command string; must be a *resident* watch command
            environment, # { packages = [ ... ]; env = { ... }; }
            name ? "faz-project",
          }:
          let
            watcherBin = pkgs.writeShellApplication {
              name = "faz-watcher";
              runtimeInputs = environment.packages or [ ];
              runtimeEnv = environment.env or { };
              text = ''
                exec ${watcher}
              '';
            };
            manifest = pkgs.writeText "faz-manifest.json" (
              builtins.toJSON {
                schemaVersion = 1;
                inherit name;
                watcher.exec = lib.getExe watcherBin;
              }
            );
          in
          pkgs.symlinkJoin {
            name = "faz-${name}";
            paths = [ faz-unwrapped ];
            nativeBuildInputs = [ pkgs.makeWrapper ];
            postBuild = ''
              wrapProgram $out/bin/faz \
                --set FAZ_MANIFEST ${manifest} \
                --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.git pkgs.gh ]}
            '';
            meta.mainProgram = "faz";
          };

        # Drop-in mkShell replacement: takes every mkShell argument unchanged;
        # the single addition is `watcher`. The shell's packages/buildInputs/
        # nativeBuildInputs feed the watch command's PATH, any additional
        # attributes become env vars (exactly like mkShell) for both the shell
        # and the watcher, and the configured `faz` command is injected.
        mkFazShell =
          { watcher, ... }@args:
          let
            shellArgs = builtins.removeAttrs args [ "watcher" ];
            watcherPackages =
              (args.packages or [ ])
              ++ (args.buildInputs or [ ])
              ++ (args.nativeBuildInputs or [ ]);
            # mkShell arguments that are structural, not env vars.
            structural = [
              "name"
              "packages"
              "buildInputs"
              "nativeBuildInputs"
              "propagatedBuildInputs"
              "propagatedNativeBuildInputs"
              "inputsFrom"
              "shellHook"
              "env"
              "meta"
              "passthru"
            ];
            watcherEnv = (args.env or { }) // builtins.removeAttrs shellArgs structural;
            faz = buildFazProject {
              inherit watcher;
              name = args.name or "faz-project";
              environment = {
                packages = watcherPackages;
                env = watcherEnv;
              };
            };
          in
          pkgs.mkShell (shellArgs // { packages = (args.packages or [ ]) ++ [ faz ]; });

        # The faz GitHub bot as a committable artifact: on review-branch PRs,
        # everyone `faz status` says has actions to take gets requested as a
        # reviewer (or @-mentioned when they can't be). Note ''${{ ... }}
        # escapes Nix interpolation; the file contains literal ${{ ... }}.
        reviewBotWorkflow = pkgs.writeText "faz-review-bot.yml" ''
          name: faz review bot
          on:
            pull_request:
              types: [opened, reopened]

          permissions:
            pull-requests: write
            contents: read

          jobs:
            request-reviewers:
              if: startsWith(github.head_ref, 'review-')
              runs-on: ubuntu-latest
              steps:
                - uses: actions/checkout@v4
                - uses: DeterminateSystems/nix-installer-action@v16
                - uses: DeterminateSystems/magic-nix-cache-action@v8
                - name: who has actions to take
                  id: faz
                  run: |
                    nix develop -c faz status --json | tee status.json || true
                    echo "users=$(jq -r '.actions | keys | join(",")' status.json)" >> "$GITHUB_OUTPUT"
                - name: request reviews
                  if: steps.faz.outputs.users
                  env:
                    GH_TOKEN: ''${{ github.token }}
                    AUTHOR: ''${{ github.event.pull_request.user.login }}
                  run: |
                    users=$(tr ',' '\n' <<<"''${{ steps.faz.outputs.users }}" | grep -vix "$AUTHOR" | paste -sd, -)
                    if [ -n "$users" ]; then
                      gh pr edit ''${{ github.event.pull_request.number }} --add-reviewer "$users" \
                        || gh pr comment ''${{ github.event.pull_request.number }} \
                             --body "faz: action needed from $(sed 's/[^,]*/@&/g' <<<"$users")"
                    fi
          '';

        # The merge gate: every PR runs `faz status`; exit 1 (open CRs or
        # orphan XCRs) is a red X. CR-soon/CR-later never block, by design.
        fazGateWorkflow = pkgs.writeText "faz-gate.yml" ''
          name: faz gate
          on:
            pull_request:

          permissions:
            contents: read

          jobs:
            faz-gate:
              name: faz-gate
              runs-on: ubuntu-latest
              steps:
                - uses: actions/checkout@v4
                - uses: DeterminateSystems/nix-installer-action@v16
                - uses: DeterminateSystems/magic-nix-cache-action@v8
                - name: no open reviews may merge
                  run: nix develop -c faz status
        '';

        # Workflows cannot *prevent* pushes — that is a repository ruleset,
        # applied once via the API (the installer prints the command). This
        # targets the default branch whatever its name: changes arrive as
        # PRs, and the faz-gate check must be green.
        fazRuleset = pkgs.writeText "faz-ruleset.json" (
          builtins.toJSON {
            name = "faz: no direct pushes, no open reviews";
            target = "branch";
            enforcement = "active";
            conditions.ref_name = {
              include = [ "~DEFAULT_BRANCH" ];
              exclude = [ ];
            };
            rules = [
              { type = "deletion"; }
              { type = "non_fast_forward"; }
              {
                type = "pull_request";
                parameters = {
                  required_approving_review_count = 0;
                  dismiss_stale_reviews_on_push = false;
                  require_code_owner_review = false;
                  require_last_push_approval = false;
                  required_review_thread_resolution = false;
                };
              }
              {
                type = "required_status_checks";
                parameters = {
                  strict_required_status_checks_policy = false;
                  required_status_checks = [ { context = "faz-gate"; } ];
                };
              }
            ];
          }
        );

        # shellHook snippet: materialize the bot workflow, the merge gate,
        # and the branch ruleset into the repo. Installs when missing; never
        # clobbers locally-edited copies (warns instead). Workflows must be
        # committed for GitHub to see them; the ruleset is applied once via
        # the printed gh command.
        installGithubActions = ''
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
          faz_install ${reviewBotWorkflow} .github/workflows/faz-review-bot.yml || true
          faz_install ${fazGateWorkflow} .github/workflows/faz-gate.yml || true
          if faz_install ${fazRuleset} .github/faz-ruleset.json; then
            echo "faz: protect the default branch (once, needs admin):"
            echo "       gh api repos/{owner}/{repo}/rulesets --method POST --input .github/faz-ruleset.json"
          fi
          unset -f faz_install
        '';

        # Backwards-compatible alias (originally installed only the bot).
        installGithubBot = installGithubActions;

        rustToolchain = with pkgs; [
          cargo
          rustc
          rust-analyzer
          clippy
          rustfmt
          cargo-watch
        ];
      in
      {
        packages = {
          default = faz-unwrapped;
          # `nix run .#dogfood` — faz configured for developing faz itself.
          dogfood = buildFazProject {
            name = "faz-dev";
            watcher = "cargo watch -x check";
            environment.packages = rustToolchain;
          };
        };

        lib = {
          inherit
            buildFazProject
            mkFazShell
            installGithubActions
            installGithubBot
            reviewBotWorkflow
            fazGateWorkflow
            fazRuleset
            ;
        };

        devShells = {
          # Dogfooding by default: enter the shell, run `faz`.
          default = mkFazShell {
            name = "faz";
            watcher = "cargo watch -x check";
            packages = rustToolchain;
          };
          # Escape hatch: plain toolchain, usable even when faz itself
          # doesn't build (the default shell needs a working faz).
          bootstrap = pkgs.mkShell { packages = rustToolchain; };
        };

        checks.package = faz-unwrapped;

        formatter = pkgs.nixfmt-rfc-style;
      }
    );
}
