# Application group `viewers`. Lean profiles get Zathura (MuPDF, DjVu and
# comic-book plugins; no PostScript, whose Ghostscript closure is large) and
# imv. Full profiles keep their native viewers; Xfce and LXQt, which have no
# document viewer, get Zathura too.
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
