# Rot branding: editable SVG sources and deterministic exports.
#
#   share/rot/branding/{rot-mark,rot-wordmark,rot-lockup}.svg        black ink (source)
#   share/rot/branding/{rot-mark,rot-wordmark,rot-lockup}-light.svg  black ink, for light backgrounds
#   share/rot/branding/{rot-mark,rot-wordmark,rot-lockup}-dark.svg   white ink, for dark backgrounds
#   share/rot/branding/rot-icon.svg                                  application icon (white mark on black tile)
#   share/rot/branding/png/<name>-<size>.png    <name> as above; <size> is the pixel height
#   share/rot/branding/m1n1-logo-256.png        256x256 white mark on black, for boot.m1n1CustomLogo
#   share/pixmaps/rot.png                       rot-icon, 256x256
#   share/icons/hicolor/scalable/apps/rot.svg   rot-icon
#   share/icons/hicolor/<s>x<s>/apps/rot.png    rot-icon at every export size
#
# PNGs are rendered with resvg at fixed sizes and without system fonts (the
# artwork has no text), so the exports are reproducible.
{
  lib,
  stdenvNoCC,
  resvg,
}:
let
  sizes = [
    16
    24
    32
    48
    64
    128
    256
    512
  ];

  sources = {
    rot-mark = ./rot-mark.svg;
    rot-wordmark = ./rot-wordmark.svg;
    rot-lockup = ./rot-lockup.svg;
  };

  # Square artwork is rendered at size x size; wordmark and lockup keep their
  # aspect ratio and use size as the height.
  square = name: name == "rot-mark" || name == "rot-icon" || lib.hasPrefix "rot-mark-" name;

  # m1n1 draws its logo on a black framebuffer before Linux starts.
  m1n1Logo = builtins.toFile "rot-m1n1-logo.svg" ''
    <?xml version="1.0" encoding="UTF-8"?>
    <svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="-6 -6 28 28">
      <rect x="-6" y="-6" width="28" height="28" fill="#000000"/>
      <path fill="#ffffff" fill-rule="evenodd" d="M0 0H16V16H0Z M2 2V14H14V2Z M8 4L12 8L8 12L4 8Z"/>
    </svg>
  '';
in
stdenvNoCC.mkDerivation {
  pname = "rot-branding";
  version = "1";

  dontUnpack = true;
  nativeBuildInputs = [ resvg ];

  installPhase = ''
    runHook preInstall

    brand=$out/share/rot/branding
    mkdir -p "$brand/png" "$out/share/pixmaps" "$out/share/icons/hicolor/scalable/apps" \
      "$out/share/doc/rot-branding"

    ${lib.concatStrings (
      lib.mapAttrsToList (name: src: ''
        if ! grep -q 'fill="#000000"' ${src}; then
          echo "rot-branding: ${name}.svg must draw its ink with fill=\"#000000\"" >&2
          exit 1
        fi
        install -m 0644 ${src} "$brand/${name}.svg"
        install -m 0644 ${src} "$brand/${name}-light.svg"
        sed 's/fill="#000000"/fill="#ffffff"/g' ${src} > "$brand/${name}-dark.svg"
      '') sources
    )}
    install -m 0644 ${./rot-icon.svg} "$brand/rot-icon.svg"

    render() {
      local name="$1" size="$2"
      if [ "$3" = square ]; then
        resvg --skip-system-fonts -w "$size" -h "$size" "$brand/$name.svg" "$brand/png/$name-$size.png"
      else
        resvg --skip-system-fonts -h "$size" "$brand/$name.svg" "$brand/png/$name-$size.png"
      fi
    }

    ${lib.concatMapStrings
      (
        name:
        lib.concatMapStrings (size: ''
          render ${name} ${toString size} ${if square name then "square" else "aspect"}
        '') sizes
      )
      (
        lib.concatMap (n: [
          n
          "${n}-light"
          "${n}-dark"
        ]) (builtins.attrNames sources)
        ++ [ "rot-icon" ]
      )
    }

    resvg --skip-system-fonts -w 256 -h 256 ${m1n1Logo} "$brand/m1n1-logo-256.png"

    install -m 0644 "$brand/png/rot-icon-256.png" "$out/share/pixmaps/rot.png"
    install -m 0644 "$brand/rot-icon.svg" "$out/share/icons/hicolor/scalable/apps/rot.svg"
    ${lib.concatMapStrings (size: ''
      install -D -m 0644 "$brand/png/rot-icon-${toString size}.png" \
        "$out/share/icons/hicolor/${toString size}x${toString size}/apps/rot.png"
    '') sizes}

    install -m 0644 ${./LICENSE} "$out/share/doc/rot-branding/LICENSE"

    runHook postInstall
  '';

  passthru = {
    inherit sizes;
    m1n1Logo = "share/rot/branding/m1n1-logo-256.png";
  };

  meta = {
    description = "Rot logo mark, wordmark, lockup and application icon";
    license = lib.licenses.cc-by-sa-40;
    platforms = lib.platforms.all;
  };
}
