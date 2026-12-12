# Integration tests. Each one boots a NixOS virtual machine with a real
# Cargo, rustc, git and sccache, installs cargo-keep the way `cargo install`
# would, and runs every script in ./scenarios as an ordinary user.
#
# A machine that is thrown away afterwards is what makes the destructive
# scenarios possible: moving the clock, filling a disk, tidying `/` as root.
#
#   nix-build release.nix -A integration                 # both
#   nix-build release.nix -A integration.newer-layout    # one
#
# Needs a Linux builder. KVM makes it take minutes instead of an hour.
{ pkgs }:

let
  toolchains = import ./toolchains.nix { inherit pkgs; };
  cargo-keep = import ../../default.nix { inherit pkgs; };

  suite = pkgs.lib.fileset.toSource {
    root = ./.;
    fileset = pkgs.lib.fileset.unions [
      ./lib.sh
      ./scenarios
      ./fixture
    ];
  };

  scenarios = map (pkgs.lib.removeSuffix ".sh") (
    builtins.filter (pkgs.lib.hasSuffix ".sh") (builtins.attrNames (builtins.readDir ./scenarios))
  );

  makeTest =
    {
      name,
      layout,
      toolchain,
      olderToolchain ? null,
    }:
    pkgs.testers.runNixOSTest {
      name = "cargo-keep-${name}";
      globalTimeout = 3 * 60 * 60;

      nodes.machine =
        { pkgs, ... }:
        {
          virtualisation.memorySize = 3072;
          virtualisation.cores = 4;
          virtualisation.diskSize = 6144;

          users.users.alice = {
            isNormalUser = true;
            extraGroups = [ "wheel" ];
          };
          security.sudo.wheelNeedsPassword = false;

          environment.systemPackages = [
            toolchain
            pkgs.gcc
            pkgs.git
            pkgs.sccache
          ];
          environment.etc."cargo-keep-tests".source = suite;
          environment.variables = {
            CARGO_KEEP_PACKAGE = "${cargo-keep}/bin/cargo-keep";
            EXPECTED_VERSION = cargo-keep.version;
            EXPECTED_LAYOUT = layout;
            CARGO_KEEP_THROWAWAY_HOME = "/home/alice";
            CARGO_NET_OFFLINE = "true";
          }
          // pkgs.lib.optionalAttrs (olderToolchain != null) {
            OLDER_TOOLCHAIN = "${olderToolchain}";
          };
        };

      testScript = ''
        machine.wait_for_unit("multi-user.target")
        for scenario in ${builtins.toJSON scenarios}:
            with subtest(scenario):
                machine.succeed(
                    f"su - alice -c 'bash /etc/cargo-keep-tests/scenarios/{scenario}.sh' >&2",
                    timeout=3600,
                )
      '';
    };
in
{
  older-layout = makeTest {
    name = "older-layout";
    layout = "older";
    toolchain = toolchains.older;
  };
  newer-layout = makeTest {
    name = "newer-layout";
    layout = "newer";
    toolchain = toolchains.newer;
    olderToolchain = toolchains.older;
  };
}
