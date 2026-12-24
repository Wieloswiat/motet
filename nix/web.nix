{ pkgs, src }:
let
  inherit (pkgs) lib;
  node = pkgs.nodejs-slim_24;
  pnpm = pkgs.pnpm_10;
  pnpmWorkspaces = [
    "@motet/web..."
    "@motet/theme-creator..."
  ];
  manifests = [
    (src + "/package.json")
    (src + "/pnpm-lock.yaml")
    (src + "/pnpm-workspace.yaml")
    (src + "/apps/web/package.json")
    (src + "/apps/theme-creator/package.json")
    (src + "/packages/design/package.json")
    (src + "/packages/lexicons/package.json")
  ];
  source =
    paths:
    lib.fileset.toSource {
      root = src;
      fileset = lib.fileset.unions paths;
    };
  web = pkgs.stdenvNoCC.mkDerivation {
    pname = "motet-web";
    version = "0.0.0";
    src = source (
      manifests
      ++ [
        (src + "/tsconfig.base.json")
        (src + "/apps/web")
        (src + "/apps/theme-creator")
        (src + "/packages/design")
        (src + "/packages/lexicons")
      ]
    );
    strictDeps = true;
    inherit pnpmWorkspaces;
    pnpmDeps = pkgs.fetchPnpmDeps {
      inherit pnpm pnpmWorkspaces;
      pname = "motet-web";
      src = source manifests;
      fetcherVersion = 4;
      hash = "sha256-hv3kbETCPW/aaMVv7+aBJ7fIP0r3lisUPShXrRWojdg=";
    };
    nativeBuildInputs = [
      node
      pnpm
      pkgs.pnpmConfigHook
    ];
    buildPhase = ''
      runHook preBuild
      pnpm --filter @motet/web run prepare
      pnpm --filter @motet/web run build
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      mkdir -p "$out"
      cp -r apps/web/build/. "$out/"
      printf '%s\n' '{"type":"module"}' > "$out/package.json"
      runHook postInstall
    '';
  };
in
{
  packages = lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
    web-image = pkgs.dockerTools.streamLayeredImage {
      name = "motet-web";
      tag = "dev";
      config = {
        Entrypoint = [
          (lib.getExe node)
          "${web}/index.js"
        ];
        User = "65534:65534";
        ExposedPorts."3000/tcp" = { };
        Env = [
          "NODE_ENV=production"
          "NODE_EXTRA_CA_CERTS=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
        ];
      };
    };
  };
}
