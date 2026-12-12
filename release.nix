# What CI builds.
#
#   nix-build release.nix -A cargo-keep     # the tool, with its unit tests
#   nix-build release.nix -A integration    # NixOS virtual machines, see tests/integration
{ pkgs ? import ./nixpkgs.nix { } }:

let
  # The integration tests boot Linux machines whatever the host is. On a Mac
  # they need a Linux builder.
  linuxPkgs =
    if pkgs.stdenv.hostPlatform.isLinux then
      pkgs
    else
      import ./nixpkgs.nix {
        system = builtins.replaceStrings [ "darwin" ] [ "linux" ] pkgs.stdenv.hostPlatform.system;
      };
in
{
  cargo-keep = import ./default.nix { inherit pkgs; };
  integration = import ./tests/integration { pkgs = linuxPkgs; };
  integration-on-host = import ./tests/integration/on-host.nix { inherit pkgs; };
}
