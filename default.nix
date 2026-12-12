{ pkgs ? import ./nixpkgs.nix { } }:

pkgs.rustPlatform.buildRustPackage {
  pname = "cargo-keep";
  version = (pkgs.lib.importTOML ./Cargo.toml).package.version;

  src = pkgs.lib.fileset.toSource {
    root = ./.;
    fileset = pkgs.lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./src ];
  };

  cargoLock.lockFile = ./Cargo.lock;
}
