# flake.nix of a preinstalled host, the same structure rot-install writes
# (docs/architecture.md, "Host flake layout").
{
  flakeUrl,
  hostName,
  system,
  platform,
}:
''
  {
    description = "Rot host ${hostName}";

    inputs = {
      rot.url = ${builtins.toJSON flakeUrl};
      nixpkgs.follows = "rot/nixpkgs";
    };

    outputs =
      {
        self,
        rot,
        nixpkgs,
        ...
      }:
      {
        nixosConfigurations."${hostName}" = rot.lib.mkSystem {
          system = "${system}";
          platform = "${platform}";
          hostName = "${hostName}";
          hostSource = self;
          inherit nixpkgs;
          modules = [
            ./configuration.nix
            ./hardware-configuration.nix
            ./rot.nix
          ];
        };
      };
  }
''
