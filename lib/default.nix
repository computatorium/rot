# Small library exported as `rot.lib`.
#
#   mkSystem      build a Rot host from ordinary NixOS modules
#   catalogJson   serializable projection of catalog.nix for the installer
#   release       release metadata (release/release.nix)
{
  self,
  nixpkgs,
  apple-silicon,
}:
let
  inherit (nixpkgs) lib;

  catalog = import ../catalog.nix;
  release = import ../release/release.nix;

  # Only plain data crosses into the installer image. Module paths are
  # dropped here: `builtins.toJSON` on a path would copy the module into the
  # store and reference it from the image.
  projectCatalog =
    let
      desktop = id: d: {
        inherit id;
        inherit (d)
          name
          description
          preset
          display
          session
          login
          platforms
          themes
          defaultTheme
          provides
          protected
          ;
      };
      group = id: g: {
        inherit id;
        inherit (g)
          name
          description
          category
          graphical
          platforms
          defaults
          hardware
          notes
          ;
      };
      theme = id: t: {
        inherit id;
        inherit (t)
          name
          description
          kind
          modes
          desktops
          ;
      };
      machine = id: m: {
        inherit id;
        inherit (m)
          name
          platform
          match
          laptop
          internalDisplay
          touchBar
          notes
          ;
      };
    in
    {
      inherit (catalog) schema categories;
      desktops = lib.mapAttrsToList desktop catalog.desktops;
      groups = lib.mapAttrsToList group catalog.groups;
      themes = lib.mapAttrsToList theme catalog.themes;
      machines = lib.mapAttrsToList machine catalog.machines;
    };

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
  #   system      "x86_64-linux" or "aarch64-linux"
  #   platform    "pc" or "apple-silicon"
  #   hostName    flake attribute name of this host (used by `rot`)
  #   hostSource  the host flake's `self`; linked into each generation so the
  #               exact evaluated source and lockfile stay with the closure
  #   nixpkgs     the host's nixpkgs input (follows Rot's by default)
  #   modules     the host's own modules (configuration.nix, hardware, rot.nix)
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
