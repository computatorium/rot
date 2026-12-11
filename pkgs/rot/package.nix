# The Rot crate, unwrapped: `bin/rot` (management) in `out` and
# `bin/rot-install` (installer) in `installer`. Tool paths are injected by
# the thin wrappers in ./wrappers.nix so that changing the Nix package or the
# rebuild tool never recompiles the crate.
{
  lib,
  rustPlatform,
  installShellFiles,
  stdenv,
}:
let
  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./src
    ];
  };
in
rustPlatform.buildRustPackage {
  pname = "rot-unwrapped";
  version = (lib.importTOML ./Cargo.toml).package.version;
  inherit src;

  cargoLock.lockFile = ./Cargo.lock;

  outputs = [
    "out"
    "installer"
  ];

  nativeBuildInputs = [ installShellFiles ];

  # The check phase runs the unit tests with the release profile, reusing the
  # dependencies the build phase compiled.
  postInstall = ''
    mkdir -p $installer/bin
    mv $out/bin/rot-install $installer/bin/rot-install
  ''
  + lib.optionalString (stdenv.buildPlatform.canExecute stdenv.hostPlatform) ''
    installShellCompletion --cmd rot \
      --bash <($out/bin/rot completions bash) \
      --zsh <($out/bin/rot completions zsh) \
      --fish <($out/bin/rot completions fish)
  '';

  meta = {
    description = "Rot distribution management command and installer";
    license = lib.licenses.gpl3Plus;
    platforms = [
      "x86_64-linux"
      "aarch64-linux"
    ];
    mainProgram = "rot";
  };
}
