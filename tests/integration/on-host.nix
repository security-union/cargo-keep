# The same scenarios without a virtual machine, for macOS: a shell with the
# tools they use, in which ./run-on-host.sh runs them in a throwaway home.
#
#   nix-shell release.nix -A integration-on-host.newer-layout \
#     --run 'bash tests/integration/run-on-host.sh'
{ pkgs }:

let
  toolchains = import ./toolchains.nix { inherit pkgs; };
  cargo-keep = import ../../default.nix { inherit pkgs; };

  makeShell =
    {
      layout,
      toolchain,
      olderToolchain ? null,
    }:
    pkgs.mkShell (
      {
        packages = [
          toolchain
          pkgs.bashInteractive
          pkgs.coreutils
          pkgs.findutils
          pkgs.flock
          pkgs.git
          pkgs.gnugrep
          pkgs.gnused
          pkgs.sccache
        ];
        CARGO_KEEP_PACKAGE = "${cargo-keep}/bin/cargo-keep";
        EXPECTED_VERSION = cargo-keep.version;
        EXPECTED_LAYOUT = layout;
      }
      // pkgs.lib.optionalAttrs (olderToolchain != null) {
        OLDER_TOOLCHAIN = "${olderToolchain}";
      }
    );
in
{
  older-layout = makeShell {
    layout = "older";
    toolchain = toolchains.older;
  };
  newer-layout = makeShell {
    layout = "newer";
    toolchain = toolchains.newer;
    olderToolchain = toolchains.older;
  };
}
