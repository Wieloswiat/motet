{
  pkgs,
  crane,
  rustToolchain,
}:
let
  inherit (pkgs) lib;
  craneLib = (crane.mkLib pkgs).overrideToolchain (_: rustToolchain);
  rev = "4a8b9a4a94454b4a9816963de74c39266bc26b94";

  src = pkgs.fetchgit {
    url = "https://tangled.org/ngerakines.me/atproto-crates";
    inherit rev;
    hash = "sha256-bPrhlO7sOpcOVPaobB8mRiQ8DtDoVI8kQANC325hb/0=";
    # The only submodule contains DASL test vectors, not server sources.
    fetchSubmodules = false;
  };

  common = {
    pname = "pds-rs";
    version = "0.15.0";
    # Keep the lexicons, migrations, CSS and fonts embedded by the PDS build.
    inherit src;
    strictDeps = true;
    nativeBuildInputs = [ pkgs.pkg-config ];
    buildInputs = lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ pkgs.libiconv ];
    # Match Dockerfile.pds. SQLite stores accounts, repositories and blob bytes.
    cargoExtraArgs = "--locked -p atproto-pds --bin pds --features clap,smtp,metrics,hickory-dns";
    BUILD_REV = rev;
    doCheck = false;
  };

  cargoArtifacts = craneLib.buildDepsOnly common;
in
craneLib.buildPackage (
  common
  // {
    inherit cargoArtifacts;
    # See ADRs 0029, 0030 and 0041 for the local patches.
    patches = [
      ../patches/player-portal.patch
      ../patches/player-reserved-handles.patch
      ../patches/player-scene-consent.patch
    ];
    postPatch = ''
      substituteInPlace crates/atproto-pds/src/http/portal.rs \
        --replace-fail '@MOTET_ICON@' "$(base64 -w0 ${../../apps/web/src/lib/assets/favicon.svg})"
      cat ${../patches/player-portal.css} >> crates/atproto-pds/src/http/portal.css
    '';

    meta = {
      description = "AT Protocol Personal Data Server with Spaces support";
      homepage = "https://tangled.org/ngerakines.me/atproto-crates";
      license = lib.licenses.mit;
      mainProgram = "pds";
    };
  }
)
