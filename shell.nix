{ pkgs ? import ./nixpkgs.nix { } }:

pkgs.mkShell {
  packages = [
    pkgs.cargo
    pkgs.rustc
    pkgs.clippy
    pkgs.rustfmt
    pkgs.rust-analyzer
    pkgs.git
    pkgs.gh
    pkgs.release-plz
  ];
}
