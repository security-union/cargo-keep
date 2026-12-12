{ pkgs ? import ./nixpkgs.nix { } }:

pkgs.rustPlatform.buildRustPackage {
  pname = "cargo-keep";
  version = "0.1.0";

  src = pkgs.lib.fileset.toSource {
    root = ./.;
    fileset = pkgs.lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./src ];
  };

  cargoLock.lockFile = ./Cargo.lock;
}
