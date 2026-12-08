{
  description = "Project development shell";

  inputs = {
    # `flake:nixpkgs` resolves through the Nix registry. On a Rot system the
    # registry entry `nixpkgs` points at the exact Nixpkgs revision of the
    # installed Rot release, so the first `nix flake lock` pins this project
    # to the package set the system already has (binary-cache hits, no
    # second copy of Nixpkgs). `nix flake update` later moves the project to
    # whatever release the system follows at that time.
    #
    # To follow a Rot release explicitly instead, use the same reference as
    # the `rot` input in /etc/nixos/flake.nix:
    #
    #   rot.url = "<Rot flake reference>";
    #   nixpkgs.follows = "rot/nixpkgs";
    nixpkgs.url = "flake:nixpkgs";
  };

  outputs =
    { nixpkgs, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          # Tools available inside the project. Compilers and language
          # toolchains belong here rather than in the system configuration,
          # for example:
          #   Rust     cargo rustc rustfmt clippy rust-analyzer
          #   Python   (python3.withPackages (ps: [ ps.requests ])) ruff
          #   Node.js  nodejs pnpm
          #   C/C++    gcc gnumake cmake pkg-config
          #   Go       go gopls
          packages = with pkgs; [ ];

          # Commands run when the shell is entered (by `nix develop` or by
          # direnv through .envrc).
          shellHook = "";
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt-tree);
    };
}
