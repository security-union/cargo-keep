# The Cargo versions the scenarios run against, one per build layout.
# nixpkgs carries a single Rust version, so these come from rust-overlay,
# which repackages the official releases. Bump rev and sha256 together.
{ pkgs }:

let
  rustOverlay = import (fetchTarball {
    url = "https://github.com/oxalica/rust-overlay/archive/4e81a34ecf6f8bb19dd28a404b2682af0ae7f6f3.tar.gz";
    sha256 = "1v598scfg7bisw26xz37h63v793kx6lc1298g09fc92y9p2fcrm8";
  });
  rustBin = (pkgs.extend rustOverlay).rust-bin;
in
{
  # Last release with `deps/` and `.fingerprint/`.
  older = rustBin.stable."1.99.1".minimal;
  # `build/<package>/<hash>/`, introduced in Cargo 1.100.
  newer = rustBin.stable."1.100.1".minimal;
}
