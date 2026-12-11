# Application group `development`: development conveniences that work in
# every profile, including console-only installations.
#
#   - Git (programs.git).
#   - direnv with nix-direnv (programs.direnv; nix-direnv is built against
#     the system's `config.nix.package`, i.e. Lix). Shell hooks are added
#     for the shells the upstream module supports; nix-direnv caches the
#     evaluated environment and keeps it GC-rooted, so entering a project
#     directory does not re-evaluate unchanged flakes.
#   - Nix editor tooling: the nil language server and nixfmt (the official
#     formatter) for editing /etc/nixos and project flakes.
#
# Language toolchains are deliberately not installed system-wide; each
# project declares them in its own shell. The `project-shell` template
# (templates/project-shell in the Rot flake) contains a flake with a
# devShell and an `.envrc`:
#
#   nix flake init -t <Rot flake reference>#project-shell
#   direnv allow
{
  config,
  lib,
  pkgs,
  ...
}:
let
  enabled = config.rot.groups.development.enable;
in
{
  config = lib.mkIf enabled {
    programs.git.enable = lib.mkDefault true;

    programs.direnv = {
      enable = lib.mkDefault true;
      nix-direnv.enable = lib.mkDefault true;
    };

    environment.systemPackages = with pkgs; [
      nil
      nixfmt
    ];
  };
}
