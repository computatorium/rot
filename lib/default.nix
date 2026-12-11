# `rot.lib`: mkSystem, catalog, catalogJson (/etc/rot/catalog.json),
# release (release/release.nix) and sourceInfo.
{
  self,
  nixpkgs,
  apple-silicon,
}:
let
  inherit (nixpkgs) lib;

  catalog = import ../catalog.nix;
  release = import ../release/release.nix;

  projectCatalog = {
    inherit (catalog) schema categories;
  }
  // lib.genAttrs [ "desktops" "groups" "themes" "machines" ] (
    kind: lib.mapAttrsToList (id: entry: entry // { inherit id; }) catalog.${kind}
  );

  # Locked identity of this Rot source. `self.rev` exists only for clean
  # Git/GitHub sources; installers built from a dirty tree omit it and the
  # installer then locks the host flake over the network.
  sourceInfo = {
    inherit (release) version flakeUrl stateVersion;
    rev = self.rev or null;
    narHash = self.narHash or null;
    lastModified = self.lastModified or null;
    nixpkgs = {
      rev = nixpkgs.rev or null;
      narHash = nixpkgs.narHash or null;
      lastModified = nixpkgs.lastModified or null;
    };
    appleSilicon = {
      rev = apple-silicon.rev or null;
      narHash = apple-silicon.narHash or null;
      lastModified = apple-silicon.lastModified or null;
    };
  };
in
{
  inherit catalog release sourceInfo;

  catalogJson = builtins.toJSON (projectCatalog // { release = sourceInfo; });

  # Build a Rot host.
  #
  #   system         "x86_64-linux" or "aarch64-linux"
  #   platform       "pc", "apple-silicon" or "vm"
  #   hostName       flake attribute name of this host (used by `rot`)
  #   hostSource     the host flake's `self`; linked into each generation so the
  #                  exact evaluated source and lockfile stay with the closure
  #   hostFlakePath  directory of the host flake (default /etc/nixos)
  #   nixpkgs        the host's nixpkgs input (follows Rot's by default)
  #   modules        the host's own modules (configuration.nix, hardware, rot.nix)
  #   specialArgs    passed to nixpkgs.lib.nixosSystem
  mkSystem =
    {
      system,
      platform,
      hostName,
      hostSource ? null,
      hostFlakePath ? "/etc/nixos",
      nixpkgs ? self.inputs.nixpkgs,
      modules ? [ ],
      specialArgs ? { },
    }:
    nixpkgs.lib.nixosSystem {
      inherit specialArgs;
      modules = [
        self.nixosModules.default
        {
          nixpkgs.hostPlatform = system;
          rot.platform = platform;
          rot.host = {
            name = hostName;
            flake = hostFlakePath;
            source = if hostSource == null then null else hostSource.outPath;
          };
        }
      ]
      ++ modules;
    };
}
