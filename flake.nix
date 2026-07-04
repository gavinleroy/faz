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

        lib = { inherit buildFazProject mkFazShell; };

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
