# Release metadata. Edited by release/prepare.sh, read by lib/default.nix.
{
  # Rot version for this source tree.
  version = "0.1.0";

  # Flake reference that installed hosts follow, e.g. "github:<owner>/rot".
  # Must name the published repository and branch or tag before installer
  # images are built; images refuse to build while this is null so that no
  # installation points at an invented location.
  flakeUrl = null;

  # Rot's own signed binary cache, used in addition to cache.nixos.org.
  # Leave empty until a cache and its public signing key exist; never add a
  # key that was not produced by `nix key generate-secret`/`convert-secret-to-public`.
  cache = {
    substituters = [ ];
    trustedPublicKeys = [ ];
  };

  # NixOS state version written into new host templates.
  stateVersion = "26.11";
}
