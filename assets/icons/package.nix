# Rot-Dark and Rot-Light: small grayscale overlays on Papirus.
#
#   share/icons/Rot-Dark/index.theme    Inherits=Papirus-Dark,hicolor
#   share/icons/Rot-Light/index.theme   Inherits=Papirus-Light,hicolor
#   share/icons/Rot-*/<size>/<context>/<name>.svg   converted Papirus artwork
#   share/icons/Rot-*/scalable/{apps,places}/       Rot's own icons (logo)
#   share/doc/rot-icons/                PROVENANCE, manifest and build script
#
# Only the finite list in ./icons.nix is converted, once, at build time; the
# rest of the lookup falls through to Papirus and hicolor. Papirus is a
# user-environment dependency so that installing the overlay installs the
# themes it inherits from.
{
  lib,
  stdenvNoCC,
  papirus-icon-theme,
  python3,
  gtk3,
}:
let
  manifest = import ./icons.nix;
in
stdenvNoCC.mkDerivation {
  pname = "rot-icons";
  version = "1-papirus${papirus-icon-theme.version}";

  dontUnpack = true;

  nativeBuildInputs = [
    python3
    gtk3 # gtk-update-icon-cache
  ];

  # The gtk3 setup hook would otherwise delete the caches built below.
  dontDropIconThemeCache = true;

  manifestJson = builtins.toJSON manifest;
  passAsFile = [ "manifestJson" ];

  installPhase = ''
    runHook preInstall

    mkdir -p "$out/share/icons"
    doc="$out/share/doc/rot-icons"

    python3 ${./rot-icon-overlay.py} \
      --papirus ${papirus-icon-theme}/share/icons \
      --papirus-version ${lib.escapeShellArg papirus-icon-theme.version} \
      --manifest "$manifestJsonPath" \
      --logo ${../logo/rot-icon.svg} \
      --out "$out/share/icons" \
      --doc "$doc"

    install -m 0644 "$manifestJsonPath" "$doc/manifest.json"
    install -m 0644 ${./rot-icon-overlay.py} "$doc/rot-icon-overlay.py"

    for theme in "$out/share/icons/Rot-Dark" "$out/share/icons/Rot-Light"; do
      gtk-update-icon-cache --force "$theme"
    done

    runHook postInstall
  '';

  propagatedUserEnvPkgs = [ papirus-icon-theme ];

  passthru = {
    inherit manifest;
    themes = [
      "Rot-Dark"
      "Rot-Light"
    ];
  };

  meta = {
    description = "Rot grayscale icon overlay themes on top of Papirus";
    # Converted Papirus artwork (GPL-3.0-only) and the Rot logo (CC-BY-SA-4.0).
    license = with lib.licenses; [
      gpl3Only
      cc-by-sa-40
    ];
    platforms = lib.platforms.linux;
  };
}
