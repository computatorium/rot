# Release metadata. Edited by release/bump.sh (version), release/prepare.sh
# (flakeUrl) and release/pin-asahi-installer.sh (asahiInstaller), read by
# lib/default.nix. Building and publishing a release refuse while flakeUrl or
# a value of asahiInstaller is null. The website needs no address: it finds
# its own on every request.
{
  # Rot version for this source tree.
  version = "0.1.0";

  # Flake reference that installed hosts follow, e.g. "github:<owner>/rot".
  # Must name the published repository and branch or tag before installer
  # images are built; images refuse to build while this is null so that no
  # installation points at an invented location. For a github: reference,
  # the website links release files it does not hold to the assets of the
  # GitHub release v<version> of that repository.
  flakeUrl = "github:computatorium/rot";

  # The Asahi installer release that the Mac bootstrap downloads and runs
  # with Rot's installer data. Copied from upstream's published release by
  # release/pin-asahi-installer.sh; never edit by hand.
  asahiInstaller = {
    version = null;
    url = null;
    sha256 = null;
  };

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
