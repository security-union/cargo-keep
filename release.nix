# What CI builds.
{ pkgs ? import ./nixpkgs.nix { } }:

{
  cargo-keep = import ./default.nix { inherit pkgs; };
}
