# crs (https://github.com/mbarbin/crs) and the parts of its dependency tree
# that nixpkgs doesn't carry. Versions and hashes come from opam-repository;
# to upgrade, bump a `version` and copy the sha256 from the package's opam file.
{
  lib,
  fetchurl,
  ocamlPackages,
  removeReferencesTo,
}:
let
  o = ocamlPackages;

  release =
    {
      repo,
      tag,
      tarball,
      sha256,
    }:
    fetchurl {
      url = "https://github.com/${repo}/releases/download/${tag}/${tarball}-${tag}.tbz";
      inherit sha256;
    };

  # One upstream release often holds several opam packages: `family` fixes the
  # source and version, and the result builds one package from it.
  family =
    src@{ tag, ... }:
    pname: deps:
    o.buildDunePackage {
      inherit pname;
      version = lib.removePrefix "v" tag;
      src = release src;
      propagatedBuildInputs = deps;
    };

  cmdlangPkg = family {
    repo = "mbarbin/cmdlang";
    tag = "0.0.11";
    tarball = "cmdlang";
    sha256 = "818cf017d4889b49121f36edf6c77b955105c2b2a79405592c5a51495cfbae4b";
  };
  pplumbingPkg = family {
    repo = "mbarbin/pplumbing";
    tag = "0.0.16";
    tarball = "pplumbing";
    sha256 = "8ae0c09fec9088bc7af60582717a9e9d8bb7703e2fbf0a1b90b82e5962ed7039";
  };
  volgoPkg = family {
    repo = "mbarbin/vcs";
    tag = "0.0.22";
    tarball = "volgo";
    sha256 = "2714935a34417be2151736a4765431746c9348db5a3b4f0eaacaf74dfaefeabb";
  };

  # nixpkgs is still on 0.15; volgo and crs need 0.17.
  spawn = family {
    repo = "janestreet/spawn";
    tag = "v0.17.0";
    tarball = "spawn";
    sha256 = "33fbb5cd4c3387a6829095cfa73d5fc2eff572be61647e6052010bfbd0c2df49";
  } "spawn" [ ];

  fpath-sexp0 = family {
    repo = "mbarbin/fpath-base";
    tag = "0.4.0";
    tarball = "fpath-base";
    sha256 = "1d7c13dd6daf879876b80b72e403ba9334b921d51397ccb3f4e3ab64bebd93f7";
  } "fpath-sexp0" [ o.fpath o.sexplib0 ];

  loc = family {
    repo = "mbarbin/loc";
    tag = "0.3.3";
    tarball = "loc";
    sha256 = "d1894623628948203f77a932d7a41a2730b17894cc79b6a7488e55f254b0bb3c";
  } "loc" [ o.dyn o.fpath o.sexplib0 o.stdune ];

  print-table = family {
    repo = "mbarbin/print-table";
    tag = "0.1.3";
    tarball = "print-table";
    sha256 = "38a408c56b7cdb379bfdac0d14791cbffb7bc27cde23bf869e0600c1cd3f1173";
  } "print-table" [ ];

  file-rewriter = family {
    repo = "mbarbin/file-rewriter";
    tag = "0.0.3";
    tarball = "file-rewriter";
    sha256 = "bcc2177b21daf06d379806045cab266ef9017968645dd8fb445594222e0f1d07";
  } "file-rewriter" [ o.fpath loc o.sexplib0 ];

  yojson-five = family {
    repo = "ocaml-community/yojson";
    tag = "3.0.0";
    tarball = "yojson";
    sha256 = "99414da7609b92a02474ef4b49ecda15edc8cbba5229341b124e7e4695c39610";
  } "yojson-five" [ o.sedlex o.yojson ];

  cmdlang = cmdlangPkg "cmdlang" [ ];
  cmdlang-to-cmdliner = cmdlangPkg "cmdlang-to-cmdliner" [ cmdlang o.cmdliner ];

  pplumbing-pp-tty = pplumbingPkg "pplumbing-pp-tty" [ loc o.pp o.stdune ];
  pplumbing-err = pplumbingPkg "pplumbing-err" [
    loc
    o.parsexp
    o.pp
    pplumbing-pp-tty
    o.sexplib0
    o.stdune
  ];
  pplumbing-log = pplumbingPkg "pplumbing-log" [ o.logs o.pp pplumbing-pp-tty ];
  pplumbing-log-cli = pplumbingPkg "pplumbing-log-cli" [
    cmdlang
    o.fmt
    o.logs
    o.pp
    pplumbing-err
    pplumbing-log
    pplumbing-pp-tty
  ];
  cmdlang-cmdliner-err-runner = pplumbingPkg "cmdlang-cmdliner-err-runner" [
    cmdlang
    cmdlang-to-cmdliner
    o.cmdliner
    pplumbing-err
  ];

  pageantty = family {
    repo = "mbarbin/git-pager";
    tag = "0.0.3";
    tarball = "pageantty";
    sha256 = "6b32385d8f487a3f9a63aeb37f49924c826a8a47e5ec370ee8b0011a41ca3acd";
  } "pageantty" [ o.pp pplumbing-err pplumbing-pp-tty ];

  volgoBase = [
    o.fpath
    fpath-sexp0
    o.pp
    pplumbing-err
    pplumbing-pp-tty
    o.sexplib0
  ];
  volgo = volgoPkg "volgo" (volgoBase ++ [ o.bitv o.dyn o.ordering ]);
  volgo-git-backend = volgoPkg "volgo-git-backend" (volgoBase ++ [ volgo ]);
  volgo-git-unix = volgoPkg "volgo-git-unix" (volgoBase ++ [ spawn volgo volgo-git-backend ]);
  volgo-hg-backend = volgoPkg "volgo-hg-backend" (volgoBase ++ [ volgo ]);
  volgo-hg-unix = volgoPkg "volgo-hg-unix" (
    volgoBase ++ [ volgo volgo-git-unix volgo-hg-backend ]
  );

  crs =
    (family {
      repo = "mbarbin/crs";
      tag = "0.0.20260307";
      tarball = "crs";
      sha256 = "77f77c61e908a6716fa876f5648f662ffaf7e24be4a7889fd6b53121592311bb";
    } "crs" [
      cmdlang
      cmdlang-cmdliner-err-runner
      o.dyn
      file-rewriter
      o.fpath
      fpath-sexp0
      loc
      o.ordering
      pageantty
      o.pp
      pplumbing-err
      pplumbing-log
      pplumbing-log-cli
      pplumbing-pp-tty
      print-table
      o.re
      o.sexplib0
      spawn
      volgo
      volgo-git-unix
      volgo-hg-unix
      o.yojson
      yojson-five
    ]).overrideAttrs
      { meta.mainProgram = "crs"; };
in
{
  # The upstream command line tool and libraries.
  inherit crs;

  # faz's bridge to the crs libraries (crs-bridge/): the crs command line tool
  # can list CRs but not edit them, and only sees git-tracked files.
  faz-crs = o.buildDunePackage {
    pname = "faz-crs";
    version = "0.1.0";
    src = lib.fileset.toSource {
      root = ../crs-bridge;
      fileset = lib.fileset.unions [
        ../crs-bridge/dune-project
        ../crs-bridge/dune
        ../crs-bridge/faz_crs.ml
      ];
    };
    buildInputs = [
      crs
      file-rewriter
      o.fpath
      loc
      volgo
      o.yojson
    ];
    nativeBuildInputs = [ removeReferencesTo ];
    # Only the executable ships: without this every faz user would download
    # the OCaml compiler through leftover path strings.
    postFixup = ''
      rm -rf $out/lib $out/nix-support
      remove-references-to -t ${o.ocaml} $out/bin/faz-crs
    '';
    disallowedReferences = [ o.ocaml ];
    meta.mainProgram = "faz-crs";
  };
}
