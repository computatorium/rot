# Application group `viewers`: PDF/document and image viewing.
#
# Lean profiles (Rot's choice):
#   - Zathura with an explicit plugin set: MuPDF (PDF, XPS, EPUB), DjVu and
#     comic books. The default `pkgs.zathura` also bundles the PostScript
#     plugin, whose libspectre/Ghostscript closure is not worth it for a
#     viewer default; the override is a symlinkJoin wrapper (no compilation).
#     Plugins are wired by the wrapper through ZATHURA_PLUGINS_PATH.
#   - imv (Wayland and X11 windowing, librsvg/libheif/libjxl/libwebp/libnsgif
#     backends at this revision).
#
# Full profiles keep their native viewers and gain only what is missing:
#   plasma    Okular, Gwenview                 (removable)
#   gnome     Papers, Loupe                    (removable)
#   xfce      Ristretto; no document viewer    -> Zathura added
#   lxqt      LXImage-Qt; no document viewer   -> Zathura added
#   mate      Atril, Eye of MATE               (removable)
#   cinnamon  Xreader, Xviewer, Pix, Xepub     (removable)
#
# Zathura is the added document viewer on Xfce and LXQt as well: Atril
# would bring WebKitGTK and TeX Live's synctex library, qpdfview is a Qt 5
# application outside LXQt 2's Qt 6 theming, and Okular brings KDE
# Frameworks.
#
# Desktop files: each Zathura plugin installs its own entry declaring its
# MIME types (`org.pwmt.zathura-pdf-mupdf.desktop`,
# `org.pwmt.zathura-djvu.desktop`); the core entry is
# `org.pwmt.zathura.desktop`. imv installs `imv.desktop`.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };
  enabled = g.enabled "viewers";

  zathura = pkgs.zathura.override {
    plugins = with pkgs.zathuraPkgs; [
      zathura_pdf_mupdf
      zathura_djvu
      zathura_cb
    ];
  };

  zathuraPdf = [
    "org.pwmt.zathura-pdf-mupdf.desktop"
    "org.pwmt.zathura.desktop"
  ];
  zathuraDjvu = [
    "org.pwmt.zathura-djvu.desktop"
    "org.pwmt.zathura.desktop"
  ];
  documentDefaults = {
    "application/pdf" = zathuraPdf;
    "application/oxps" = zathuraPdf;
    "application/epub+zip" = zathuraPdf;
    "image/vnd.djvu" = zathuraDjvu;
    "image/vnd.djvu+multipage" = zathuraDjvu;
  };

  # Explicit raster/vector types imv decodes with the backends built at this
  # revision. A glob such as image/* would also claim formats imv cannot
  # open (e.g. GIMP's image/x-xcf).
  imageTypes = [
    "image/png"
    "image/jpeg"
    "image/gif"
    "image/webp"
    "image/bmp"
    "image/x-bmp"
    "image/tiff"
    "image/svg+xml"
    "image/avif"
    "image/heif"
    "image/heic"
    "image/jxl"
    "image/x-portable-anymap"
    "image/x-portable-bitmap"
    "image/x-portable-graymap"
    "image/x-portable-pixmap"
    "image/x-tga"
  ];
in
{
  config = lib.mkMerge [
    (lib.mkIf (enabled && g.lean) {
      environment.systemPackages = [
        zathura
        pkgs.imv
      ];
      xdg.mime.defaultApplications = documentDefaults // lib.genAttrs imageTypes (_: "imv.desktop");
    })

    # Full desktops without a document viewer.
    (lib.mkIf (enabled && (g.on "xfce" || g.on "lxqt")) {
      environment.systemPackages = [ zathura ];
      xdg.mime.defaultApplications = documentDefaults;
    })

    # Removals when the group is disabled on a full desktop.
    (g.removeNative "viewers" {
      plasma = with pkgs.kdePackages; [
        okular
        gwenview
      ];
      gnome = with pkgs; [
        papers
        loupe
      ];
      xfce = [ pkgs.ristretto ];
      lxqt = [ pkgs.lxqt.lximage-qt ];
      mate = with pkgs; [
        atril
        eom
      ];
      cinnamon = with pkgs; [
        xreader
        xviewer
        pix
        xepub
      ];
    })
  ];
}
