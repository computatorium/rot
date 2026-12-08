# Rot packages for a given package set.
#
#   rotPackages = import ./pkgs { inherit pkgs; };
#
# Modules call this with tool overrides (the system's Nix and rebuild tool);
# the flake's `packages` output calls it with the package-set defaults.
{
  pkgs,
  nix ? pkgs.lixPackageSets.stable.lix,
  nixos-rebuild ? pkgs.lixPackageSets.stable.nixos-rebuild-ng,
  nixos-install ? null,
  nixos-generate-config ? null,
  nixos-enter ? null,
}:
let
  inherit (pkgs) callPackage;

  rot-unwrapped = callPackage ./rot/package.nix { };
  wrappers = callPackage ./rot/wrappers.nix {
    inherit
      rot-unwrapped
      nix
      nixos-rebuild
      nixos-install
      nixos-generate-config
      nixos-enter
      ;
  };

  palette = import ../assets/palette.nix;

  rot-branding = callPackage ../assets/logo/package.nix { };

  # Papirus without its propagated kdePackages.breeze-icons: that propagation
  # keeps breeze-icons' dev output, and with it qtbase, qtsvg and
  # extra-cmake-modules, in the closure of every graphical profile, Qt-free
  # ones included. The Papirus themes still name Breeze in Inherits; the
  # lookup falls through to hicolor where Breeze is not installed, and Plasma
  # installs Breeze itself. Costs one local copy build (not in the cache).
  papirus-icon-theme = pkgs.papirus-icon-theme.overrideAttrs {
    propagatedBuildInputs = [ pkgs.hicolor-icon-theme ];
  };
  rot-icons = callPackage ../assets/icons/package.nix { inherit papirus-icon-theme; };
  rot-plymouth = callPackage ../assets/splash/package.nix { inherit rot-branding palette; };
  rot-gtk-theme = callPackage ../themes/gtk/package.nix { inherit palette; };
  rot-qt-colors = callPackage ../themes/qt/package.nix { inherit palette; };
in
{
  inherit
    rot-unwrapped
    rot-branding
    rot-icons
    rot-plymouth
    rot-gtk-theme
    rot-qt-colors
    ;
  inherit (wrappers) rot rot-install;
}
