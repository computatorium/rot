{
  description = "Rot host rot";

  inputs = {
    # !!! CHANGE THIS before the first `nix flake lock` !!!
    # It must be the published Rot repository (and optionally a branch or
    # tag, e.g. "github:<owner>/rot/<release>"), the same reference the Rot
    # installer writes from its release metadata. OWNER is a placeholder
    # and will not resolve.
    rot.url = "github:OWNER/rot";

    # The host uses exactly the Nixpkgs revision the Rot release was built
    # and tested with; `rot update` moves both together.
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
      nixosConfigurations."rot" = rot.lib.mkSystem {
        # x86-64 UEFI PC:
        system = "x86_64-linux";
        platform = "pc";
        # Apple Silicon Mac (Asahi boot chain):
        #   system = "aarch64-linux";
        #   platform = "apple-silicon";

        # Must equal the attribute name above; `rot` builds
        # nixosConfigurations.<hostName>.
        hostName = "rot";

        # Keeps the exact evaluated source of this flake (with flake.lock)
        # referenced from every generation it builds, and is where Rot reads
        # ./rot.json (the settings `rot set` and `rot group` edit).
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
