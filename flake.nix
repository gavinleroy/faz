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

        # The CR language comes from crs (OCaml, not in nixpkgs): faz-crs is
        # the bridge executable faz runs to parse and edit CR comments.
        inherit (pkgs.callPackage ./nix/crs.nix { }) crs faz-crs;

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
          # Baked in at compile time, so even the unwrapped binary works.
          env.FAZ_CRS_BUILTIN = lib.getExe faz-crs;
          meta.mainProgram = "faz";
        };

        # The faz web SPA (SolidJS + vite), built hermetically with pnpm
        # (pnpmDeps pins the registry fetch by hash). The Rust build never
        # depends on it: the wrapped faz serves it at *runtime* through
        # FAZ_WEB_DIST — the same pattern as FAZ_MANIFEST — so editing the
        # SPA only re-wraps, never recompiles.
        webDist = pkgs.stdenv.mkDerivation (finalAttrs: {
          pname = "faz-web";
          version = "0.1.0";
          src = lib.fileset.toSource {
            root = ./web;
            fileset = lib.fileset.unions [
              ./web/package.json
              ./web/pnpm-lock.yaml
              ./web/vite.config.ts
              ./web/tsconfig.json
              ./web/biome.json
              ./web/.gitignore
              ./web/index.html
              ./web/src
            ];
          };
          nativeBuildInputs = [
            pkgs.nodejs
            # pnpm 11 on Darwin gets SIGKILL'd after install completes
            # (dangling FDs in the sandbox exit); pin an earlier line that
            # doesn't hit the bug. Dev shell can still use whatever pnpm.
            # `.override { pnpm = ...; }` is the non-deprecated way to keep
            # the top-level hook + fetcher pointed at a specific version;
            # the hook doesn't drop pnpm on PATH itself, so we still add
            # `pnpm_10` as a build input.
            pkgs.pnpm_10
            (pkgs.pnpmConfigHook.override { pnpm = pkgs.pnpm_10; })
          ];
          pnpmDeps = (pkgs.fetchPnpmDeps.override { pnpm = pkgs.pnpm_10; }) {
            inherit (finalAttrs) pname version src;
            fetcherVersion = 3;
            hash = "sha256-E5UzRCUAe7tkSSajekr2gt19GZV4ZgdGmVXUjAIWeac=";
          };
          buildPhase = ''
            runHook preBuild
            pnpm build
            runHook postBuild
          '';
          installPhase = ''
            runHook preInstall
            cp -r dist $out
            runHook postInstall
          '';
        });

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
                --set FAZ_WEB_DIST ${webDist} \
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

        # The GitHub enforcement artifacts are concrete files in gh/ — real
        # YAML, JSON, and shell, editable and lintable as themselves, with
        # no Nix string escaping. The flake only lifts them into the store
        # (and splices store paths into the shellHook below).
        #
        #   faz-review-bot.yml — on review-* PRs, request reviewers from
        #     `faz status --json` (author filtered, @-mention fallback).
        #   faz-gate.yml — every PR runs `faz status`; open CRs,
        #     XCRs, and invalid CRs are a red X. CR-soon/CR-someday never block.
        #   faz-ruleset.json — workflows cannot *prevent* pushes; the repo
        #     ruleset targets ~DEFAULT_BRANCH: PRs only, faz-gate required.
        reviewBotWorkflow = pkgs.writeText "faz-review-bot.yml" (
          builtins.readFile ./gh/faz-review-bot.yml
        );
        fazGateWorkflow = pkgs.writeText "faz-gate.yml" (builtins.readFile ./gh/faz-gate.yml);
        rulesetJson = builtins.readFile ./gh/faz-ruleset.json;
        # The hook greps GitHub's ruleset list for this; the JSON file is
        # the single source of truth for the name.
        rulesetName = (builtins.fromJSON rulesetJson).name;
        fazRuleset = pkgs.writeText "faz-ruleset.json" rulesetJson;

        # shellHook: gh/install.sh with the @vars@ spliced in. Materializes
        # the three files (install-if-missing, warn-on-drift, never clobber)
        # and auto-applies the ruleset — see the script for the retry rules.
        installGithubActions =
          builtins.replaceStrings
            [ "@git@" "@gh@" "@reviewBot@" "@gate@" "@ruleset@" "@rulesetName@" ]
            [
              (lib.getExe pkgs.git)
              (lib.getExe pkgs.gh)
              "${reviewBotWorkflow}"
              "${fazGateWorkflow}"
              "${fazRuleset}"
              (lib.escapeShellArg rulesetName)
            ]
            (builtins.readFile ./gh/install.sh);

        # Backwards-compatible alias (originally installed only the bot).
        installGithubBot = installGithubActions;

        # shellHook: plant .git/hooks/pre-commit (fmt + clippy + web check)
        # into the clone. Each installed hook carries `faz-hook-version:
        # <rev>` at the top — on shell re-entry the installer clobbers
        # when the stamp differs (Faz upgrade) and warns without touching
        # when the content differs at the same stamp (user hand-edit).
        # `self.rev` is set from a clean git tree, `self.dirtyRev` from a
        # dirty one; consumers pinning `github:...` always get `rev`.
        fazVersion = self.rev or self.dirtyRev or "unversioned";
        precommitStamped = pkgs.writeText "pre-commit" (
          builtins.replaceStrings [ "@version@" ] [ fazVersion ] (
            builtins.readFile ./hooks/pre-commit
          )
        );
        installPrecommit = builtins.replaceStrings [ "@hook@" ] [ "${precommitStamped}" ] (
          builtins.readFile ./hooks/install.sh
        );

        # Sibling checks so `nix flake check` fails on formatting / lint /
        # web-typecheck regressions — the CI backstop for anyone who
        # bypasses the local pre-commit hook.
        faz-fmt-check = faz-unwrapped.overrideAttrs (old: {
          pname = "faz-fmt";
          nativeBuildInputs = (old.nativeBuildInputs or [ ]) ++ [ pkgs.rustfmt ];
          checkPhase = "cargo fmt --check";
          installPhase = "mkdir -p $out";
        });
        faz-clippy-check = faz-unwrapped.overrideAttrs (old: {
          pname = "faz-clippy";
          nativeBuildInputs = (old.nativeBuildInputs or [ ]) ++ [ pkgs.clippy ];
          checkPhase = "cargo clippy --all-targets --release -- -D warnings";
          installPhase = "mkdir -p $out";
        });
        # Same sandbox as webDist, different build phase: run biome + tsc.
        # `biome` comes from nixpkgs rather than pnpm's platform-specific
        # optionalDeps — pnpm's Nix fetcher downloads the per-platform
        # native tarballs but doesn't reliably extract them into the
        # sandbox `node_modules/@biomejs/cli-<platform>/` where biome's
        # launcher expects them. `pkgs.biome` is always native for the
        # host system (Linux on CI, Darwin locally) and matches the
        # 2.4.15 pinned in package.json.
        webCheck = webDist.overrideAttrs (old: {
          pname = "faz-web-check";
          nativeBuildInputs = (old.nativeBuildInputs or [ ]) ++ [ pkgs.biome ];
          buildPhase = ''
            runHook preBuild
            biome check .
            ./node_modules/.bin/tsc --noEmit
            runHook postBuild
          '';
          installPhase = ''
            runHook preInstall
            mkdir -p $out && echo ok > $out/ok
            runHook postInstall
          '';
        });

        # The Claude skill that teaches an agent the CR system — a concrete
        # file in skill/, same treatment as the gh/ artifacts. Materialized
        # into .claude/skills/faz-cr/ so any Claude working in an adopting
        # repo reads, answers, and writes CR comments correctly.
        fazSkill = pkgs.writeText "SKILL.md" (builtins.readFile ./skill/SKILL.md);

        # shellHook: plant the skill (install-if-missing, warn-on-drift,
        # never clobber) and add it to .fazignore so its example markers
        # aren't scanned as real reviews — see the script for details.
        installClaudeSkill = builtins.replaceStrings [ "@skill@" ] [ "${fazSkill}" ] (
          builtins.readFile ./skill/install.sh
        );

        # One hook for everything an adopting repo wants: GitHub enforcement
        # (workflows + ruleset) plus the Claude CR skill. Composes via the
        # ordinary shellHook arg, so mkFazShell's contract is untouched.
        installFaz = installGithubActions + "\n" + installClaudeSkill;

        rustToolchain = with pkgs; [
          cargo
          rustc
          rust-analyzer
          clippy
          rustfmt
          cargo-watch
        ];

        # For hacking on the SPA (`pnpm dev` proxies to a running faz web).
        # Pin pnpm_10 so the dev shell agrees with `webDist` — otherwise
        # `web/node_modules` is populated by one version and the pre-commit
        # hook's biome/tsc are invoked under another, and pnpm 11 refuses to
        # rebuild without a TTY inside a git hook (ERR_PNPM_ABORTED_REMOVE_
        # MODULES_DIR_NO_TTY).
        webToolchain = with pkgs; [
          nodejs
          pnpm_10
        ];
      in
      {
        packages = {
          default = faz-unwrapped;
          # The built SPA on its own — `nix build .#web` (and the target
          # for resolving the pnpmDeps hash).
          web = webDist;
          # Upstream's own CLI (`crs grep`, GitHub annotations, ...), the same
          # version faz parses with.
          inherit crs faz-crs;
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
            installPrecommit
            installClaudeSkill
            installFaz
            reviewBotWorkflow
            fazGateWorkflow
            fazRuleset
            fazSkill
            ;
        };

        devShells = {
          # Dogfooding by default: enter the shell, run `faz` (or `faz web`).
          # FAZ_WEB_DIST lets a plain `cargo run -- web` serve the built SPA.
          # shellHook installs the pre-commit hook on first entry (fmt +
          # clippy + web check must pass before any commit lands).
          default = mkFazShell {
            name = "faz";
            watcher = "cargo watch -x check";
            packages = rustToolchain ++ webToolchain ++ [ faz-crs ];
            FAZ_WEB_DIST = "${webDist}";
            # Keep dev builds in /tmp so long-idle checkouts don't hoard disk;
            # macOS purges /tmp entries unused for a few days.
            CARGO_TARGET_DIR = "/tmp/faz-target";
            shellHook = installPrecommit;
          };
          # Escape hatch: plain toolchain, usable even when faz (or the
          # SPA build) is broken — so no webDist reference here.
          bootstrap = pkgs.mkShell {
            packages = rustToolchain ++ webToolchain ++ [ faz-crs ];
            CARGO_TARGET_DIR = "/tmp/faz-target";
          };
        };

        checks = {
          package = faz-unwrapped;
          fmt = faz-fmt-check;
          clippy = faz-clippy-check;
          web = webCheck;
        };

        formatter = pkgs.nixfmt-rfc-style;
      }
    );
}
