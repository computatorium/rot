{
  description = "Rot: a minimal, extensible NixOS distribution for x86-64 UEFI PCs, Apple Silicon and virtual machines";

  inputs = {
    # One shared package graph for both platforms: stable NixOS 26.11
    # ("Release NixOS 26.11", 2026-12-03). Advance only along nixos-26.11
    # channel revisions; move to 27.05 before 26.11 support ends (2027-06-30).
    nixpkgs.url = "github:NixOS/nixpkgs/dd3cfcafd3168dacca0c76edcb40f60247041ade";

    # nixos-apple-silicon `main` is tested upstream against nixos-unstable.
    # At these pins every Asahi package, toolchain and module input is
    # identical on nixos-26.11; review each bump against 26.11 before taking
    # it, and switch to a `release-26.11` branch if upstream publishes one.
    apple-silicon = {
      url = "github:nix-community/nixos-apple-silicon/63771ad9cbd476931681191c1b93cd9a8a497dc0";
      inputs.nixpkgs.follows = "nixpkgs";
      # Only its non-flake default.nix uses flake-compat; don't fetch or lock it.
      inputs.flake-compat.follows = "";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      apple-silicon,
      ...
    }:
    let
      inherit (nixpkgs) lib;

      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      rotLib = import ./lib { inherit self nixpkgs apple-silicon; };

      # Rot as a virtual machine (images/vm), one configuration per guest
      # architecture: vm-x86_64 and vm-aarch64.
      vmName = system: "vm-" + lib.removeSuffix "-linux" system;
      vmSystem =
        system:
        nixpkgs.lib.nixosSystem {
          specialArgs = {
            rotFlake = self;
          };
          modules = [
            self.nixosModules.default
            ./images/vm
            { nixpkgs.hostPlatform = system; }
          ];
        };
    in
    {
      lib = rotLib;

      # `default` is all of Rot as ordinary NixOS modules. rot.lib.mkSystem
      # is only a convenience around nixpkgs.lib.nixosSystem; importing this
      # module into any NixOS flake works the same (docs/vanilla-nixos.md).
      nixosModules = {
        default = {
          imports = [
            ./modules
            apple-silicon.nixosModules.apple-silicon-support
          ];
          rot.release = rotLib.sourceInfo // {
            inherit (rotLib.release) cache stateVersion;
          };
          rot.catalogJson = rotLib.catalogJson;
          # `rot` in the Nix registry is the installed Rot release, so
          # `nix flake init -t rot#project-shell` works offline and matches
          # the system. (`nixpkgs` is registered by nixpkgs.flake.*.)
          nix.registry.rot.flake = self;
        };
        installer = ./images/installer-common.nix;
        # Rot as a virtual machine guest; import together with `default`
        # (NixOS tests, other flakes). docs/vm.md.
        vm = {
          rot.platform = "vm";
        };
      };

      nixosConfigurations = {
        # Reference hosts. Real installations live in /etc/nixos and are
        # generated from templates/host by rot-install.
        pc = rotLib.mkSystem {
          system = "x86_64-linux";
          platform = "pc";
          hostName = "pc";
          modules = [ ./hosts/pc ];
        };
        macbook-pro-m1 = rotLib.mkSystem {
          system = "aarch64-linux";
          platform = "apple-silicon";
          hostName = "macbook-pro-m1";
          modules = [ ./hosts/macbook-pro-m1 ];
        };

        installer-pc = nixpkgs.lib.nixosSystem {
          specialArgs = {
            rotFlake = self;
          };
          modules = [
            self.nixosModules.default
            ./images/pc-iso.nix
          ];
        };
        installer-apple = nixpkgs.lib.nixosSystem {
          specialArgs = {
            rotFlake = self;
          };
          modules = [
            self.nixosModules.default
            ./images/apple-iso.nix
          ];
        };
        # The system inside the Asahi installer package (images/apple-silicon).
        asahi-package = nixpkgs.lib.nixosSystem {
          specialArgs = {
            rotFlake = self;
          };
          modules = [
            self.nixosModules.default
            ./images/apple-silicon
          ];
        };
      }
      // lib.listToAttrs (map (system: lib.nameValuePair (vmName system) (vmSystem system)) systems);

      packages = forAllSystems (
        pkgs:
        let
          rotPkgs = import ./pkgs { inherit pkgs; };
        in
        {
          inherit (rotPkgs)
            rot
            rot-install
            rot-unwrapped
            rot-branding
            rot-icons
            rot-plymouth
            rot-gtk-theme
            rot-qt-colors
            ;
          default = rotPkgs.rot;
          catalog = pkgs.writeText "rot-catalog.json" rotLib.catalogJson;
          # Every file of a release (release/default.nix). Needs builders for
          # both systems and the release values in release/release.nix.
          release = pkgs.callPackage ./release {
            inherit (rotLib) release sourceInfo;
            installerPc = self.nixosConfigurations.installer-pc;
            installerApple = self.nixosConfigurations.installer-apple;
            asahiPackage = self.nixosConfigurations.asahi-package.config.system.build.asahiPackage;
            vmImages = map (
              system: self.nixosConfigurations.${vmName system}.config.system.build.vmImage
            ) systems;
            bootstrap =
              if builtins.pathExists ./installer/bootstrap/default.nix then
                import ./installer/bootstrap
              else
                throw "installer/bootstrap/default.nix is missing; a release needs the bootstrap scripts.";
          };
        }
        // {
          vm-image =
            self.nixosConfigurations.${vmName pkgs.stdenv.hostPlatform.system}.config.system.build.vmImage;
        }
        // lib.optionalAttrs (pkgs.stdenv.hostPlatform.system == "x86_64-linux") {
          installer-pc = self.nixosConfigurations.installer-pc.config.system.build.isoImage;
        }
        // lib.optionalAttrs (pkgs.stdenv.hostPlatform.system == "aarch64-linux") {
          installer-apple = self.nixosConfigurations.installer-apple.config.system.build.isoImage;
          asahi-package = self.nixosConfigurations.asahi-package.config.system.build.asahiPackage;
        }
      );

      # The crate's build, unit tests and wrappers; no system or image builds.
      checks = lib.mapAttrs (_: p: { inherit (p) rot rot-install; }) self.packages;

      # `nix run .#vm`: a Rot desktop in QEMU (images/vm/run.nix). On macOS
      # the aarch64-linux guest is built by a Linux builder (docs/vm.md).
      apps = lib.genAttrs (systems ++ [ "aarch64-darwin" ]) (
        hostSystem:
        let
          hostPkgs = nixpkgs.legacyPackages.${hostSystem};
          guestSystem = if hostPkgs.stdenv.hostPlatform.isDarwin then "aarch64-linux" else hostSystem;
          guest = self.nixosConfigurations.${vmName guestSystem};
          withHost =
            if hostPkgs.stdenv.hostPlatform.isDarwin then
              guest.extendModules {
                modules = [ { virtualisation.vmVariant.virtualisation.host.pkgs = hostPkgs; } ];
              }
            else
              guest;
          run = hostPkgs.callPackage ./images/vm/run.nix {
            inherit guestSystem;
            vm = withHost.config.system.build.vm;
          };
        in
        {
          vm = {
            type = "app";
            program = lib.getExe run;
            meta.description = run.meta.description;
          };
        }
      );

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            rustfmt
            clippy
            rust-analyzer
            nixfmt
            jq
            resvg
            git
          ];
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt-tree);

      templates = {
        host = {
          path = ./templates/host;
          description = "Rot host configuration for /etc/nixos";
        };
        project-shell = {
          path = ./templates/project-shell;
          description = "Per-project development shell (direnv + nix develop)";
          welcomeText = ''
            # Project shell

            Add the tools this project needs to `packages` in `flake.nix`, then
            run `nix develop`, or `direnv allow` once to load the shell whenever
            you enter this directory (direnv and nix-direnv come with Rot's
            `development` group).

            In a Git repository, track the new files first: `git add flake.nix .envrc`.
            Commit `flake.lock` so everyone gets the same tools; `nix flake update`
            moves the project to the system's current package set.
          '';
        };
        default = self.templates.host;
      };
    };
}
