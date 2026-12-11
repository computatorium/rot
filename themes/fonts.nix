# Rot font catalog: the fonts `rot.appearance.fonts` offers, by role.
# Plain data; themes/palettes/default.nix validates and resolves it, and
# exports it in /etc/rot/palettes.json (`fonts`) for `rot` and the installer.
#
#   <id> = {
#     name     display name
#     family   fontconfig family name, exactly as `fc-list : family` shows it
#     package  attribute path in Nixpkgs ("inter", "ibm-plex.sans")
#     category ui, monospace, serif or emoji: the setting that may name it
#     note     one line for `rot theme fonts` and the installer
#   }
#
# Every entry is an established, openly licensed family packaged in
# Nixpkgs and checked to provide `family` (docs/fonts.md has the check).
# Packages are chosen lean: one family per package where Nixpkgs splits
# them (IBM Plex), and the Noto entries name noto-fonts-lgc-plus (Latin,
# Greek, Cyrillic: 10 MB); modules/appearance installs full Noto instead
# when rot.appearance.fonts.coverage asks for other scripts.
{
  defaults = {
    ui = "inter";
    monospace = "jetbrains-mono";
    serif = "dejavu-serif";
    emoji = "noto-color-emoji";
  };

  # rot.appearance.fonts.size, in points.
  sizes = {
    min = 6;
    max = 24;
    default = 10;
  };

  fonts = {
    # Sans-serif interface fonts ---------------------------------------------
    inter = {
      name = "Inter";
      family = "Inter";
      package = "inter";
      category = "ui";
      note = "Rot's default: designed for screens, clear at small sizes, tall x-height";
    };
    adwaita-sans = {
      name = "Adwaita Sans";
      family = "Adwaita Sans";
      package = "adwaita-fonts";
      category = "ui";
      note = "GNOME's interface font, a variation of Inter";
    };
    cantarell = {
      name = "Cantarell";
      family = "Cantarell";
      package = "cantarell-fonts";
      category = "ui";
      note = "GNOME's former interface font, humanist and round";
    };
    noto-sans = {
      name = "Noto Sans";
      family = "Noto Sans";
      package = "noto-fonts-lgc-plus";
      category = "ui";
      note = "KDE Plasma's interface font; neutral, and Noto has every script (fonts.coverage)";
    };
    dejavu-sans = {
      name = "DejaVu Sans";
      family = "DejaVu Sans";
      package = "dejavu_fonts";
      category = "ui";
      note = "Wide and robust, strong hinting for low-resolution screens";
    };
    ibm-plex-sans = {
      name = "IBM Plex Sans";
      family = "IBM Plex Sans";
      package = "ibm-plex.sans";
      category = "ui";
      note = "Engineered grotesque with a technical character";
    };
    source-sans = {
      name = "Source Sans 3";
      family = "Source Sans 3";
      package = "source-sans";
      category = "ui";
      note = "Adobe's humanist interface family, compact and friendly";
    };
    roboto = {
      name = "Roboto";
      family = "Roboto";
      package = "roboto";
      category = "ui";
      note = "Android's interface font";
    };
    open-sans = {
      name = "Open Sans";
      family = "Open Sans";
      package = "open-sans";
      category = "ui";
      note = "Open, legible humanist sans";
    };
    fira-sans = {
      name = "Fira Sans";
      family = "Fira Sans";
      package = "fira-sans";
      category = "ui";
      note = "Mozilla's humanist sans, made for small screens (large: about 100 MB)";
    };
    ubuntu-sans = {
      name = "Ubuntu Sans";
      family = "Ubuntu Sans";
      package = "ubuntu-sans";
      category = "ui";
      note = "Ubuntu's interface font";
    };
    lato = {
      name = "Lato";
      family = "Lato";
      package = "lato";
      category = "ui";
      note = "Warm, semi-rounded sans";
    };
    atkinson-hyperlegible = {
      name = "Atkinson Hyperlegible Next";
      family = "Atkinson Hyperlegible Next";
      package = "atkinson-hyperlegible-next";
      category = "ui";
      note = "Designed for low vision: every letter unmistakable";
    };
    geist = {
      name = "Geist";
      family = "Geist";
      package = "geist-font";
      category = "ui";
      note = "Swiss-style geometric sans by Vercel";
    };
    public-sans = {
      name = "Public Sans";
      family = "Public Sans";
      package = "public-sans";
      category = "ui";
      note = "Strong, neutral sans of the US Web Design System";
    };
    red-hat-text = {
      name = "Red Hat Text";
      family = "Red Hat Text";
      package = "redhat-official-fonts";
      category = "ui";
      note = "Red Hat's text face, open and sturdy";
    };
    liberation-sans = {
      name = "Liberation Sans";
      family = "Liberation Sans";
      package = "liberation_ttf";
      category = "ui";
      note = "Metric-compatible with Arial: documents keep their layout";
    };

    # Monospace ---------------------------------------------------------------
    jetbrains-mono = {
      name = "JetBrains Mono";
      family = "JetBrains Mono";
      package = "jetbrains-mono";
      category = "monospace";
      note = "Rot's default: tall x-height, clear 0/O and 1/l/I, code ligatures";
    };
    adwaita-mono = {
      name = "Adwaita Mono";
      family = "Adwaita Mono";
      package = "adwaita-fonts";
      category = "monospace";
      note = "GNOME's monospace, Iosevka tuned to match Inter";
    };
    dejavu-sans-mono = {
      name = "DejaVu Sans Mono";
      family = "DejaVu Sans Mono";
      package = "dejavu_fonts";
      category = "monospace";
      note = "Classic, wide coverage, crisp at low resolution";
    };
    noto-sans-mono = {
      name = "Noto Sans Mono";
      family = "Noto Sans Mono";
      package = "noto-fonts-lgc-plus";
      category = "monospace";
      note = "Noto's monospace companion";
    };
    ibm-plex-mono = {
      name = "IBM Plex Mono";
      family = "IBM Plex Mono";
      package = "ibm-plex.mono";
      category = "monospace";
      note = "Plex's monospace, distinctive italics";
    };
    source-code-pro = {
      name = "Source Code Pro";
      family = "Source Code Pro";
      package = "source-code-pro";
      category = "monospace";
      note = "Adobe's monospace, light and even";
    };
    fira-code = {
      name = "Fira Code";
      family = "Fira Code";
      package = "fira-code";
      category = "monospace";
      note = "Fira Mono with programming ligatures";
    };
    fira-mono = {
      name = "Fira Mono";
      family = "Fira Mono";
      package = "fira-mono";
      category = "monospace";
      note = "Mozilla's monospace, without ligatures";
    };
    hack = {
      name = "Hack";
      family = "Hack";
      package = "hack-font";
      category = "monospace";
      note = "KDE Plasma's monospace; heavy hinting for low-resolution screens";
    };
    cascadia-code = {
      name = "Cascadia Code";
      family = "Cascadia Code";
      package = "cascadia-code";
      category = "monospace";
      note = "Microsoft's terminal font, with ligatures (large: about 170 MB)";
    };
    inconsolata = {
      name = "Inconsolata";
      family = "Inconsolata";
      package = "inconsolata";
      category = "monospace";
      note = "Narrow and elegant, fits many columns";
    };
    ubuntu-sans-mono = {
      name = "Ubuntu Sans Mono";
      family = "Ubuntu Sans Mono";
      package = "ubuntu-sans-mono";
      category = "monospace";
      note = "Ubuntu's monospace";
    };
    victor-mono = {
      name = "Victor Mono";
      family = "Victor Mono";
      package = "victor-mono";
      category = "monospace";
      note = "Narrow, with cursive italics";
    };
    intel-one-mono = {
      name = "Intel One Mono";
      family = "Intel One Mono";
      package = "intel-one-mono";
      category = "monospace";
      note = "Made for legibility with low-vision developers";
    };
    atkinson-hyperlegible-mono = {
      name = "Atkinson Hyperlegible Mono";
      family = "Atkinson Hyperlegible Mono";
      package = "atkinson-hyperlegible-mono";
      category = "monospace";
      note = "The hyperlegible design as a monospace";
    };
    geist-mono = {
      name = "Geist Mono";
      family = "Geist Mono";
      package = "geist-font";
      category = "monospace";
      note = "Geist's monospace companion";
    };
    roboto-mono = {
      name = "Roboto Mono";
      family = "Roboto Mono";
      package = "roboto-mono";
      category = "monospace";
      note = "Roboto's monospace companion";
    };
    liberation-mono = {
      name = "Liberation Mono";
      family = "Liberation Mono";
      package = "liberation_ttf";
      category = "monospace";
      note = "Metric-compatible with Courier New";
    };

    # Serif -------------------------------------------------------------------
    dejavu-serif = {
      name = "DejaVu Serif";
      family = "DejaVu Serif";
      package = "dejavu_fonts";
      category = "serif";
      note = "Rot's default: sturdy screen serif, shares DejaVu's fallback package";
    };
    noto-serif = {
      name = "Noto Serif";
      family = "Noto Serif";
      package = "noto-fonts-lgc-plus";
      category = "serif";
      note = "Noto's serif, calm and even";
    };
    source-serif = {
      name = "Source Serif 4";
      family = "Source Serif 4";
      package = "source-serif";
      category = "serif";
      note = "Adobe's transitional serif with optical sizes";
    };
    ibm-plex-serif = {
      name = "IBM Plex Serif";
      family = "IBM Plex Serif";
      package = "ibm-plex.serif";
      category = "serif";
      note = "Plex's serif";
    };
    liberation-serif = {
      name = "Liberation Serif";
      family = "Liberation Serif";
      package = "liberation_ttf";
      category = "serif";
      note = "Metric-compatible with Times New Roman";
    };
    merriweather = {
      name = "Merriweather";
      family = "Merriweather";
      package = "merriweather";
      category = "serif";
      note = "Designed for reading on screens, large x-height";
    };
    libertinus-serif = {
      name = "Libertinus Serif";
      family = "Libertinus Serif";
      package = "libertinus";
      category = "serif";
      note = "Book face with mathematics support";
    };
    eb-garamond = {
      name = "EB Garamond";
      family = "EB Garamond";
      package = "eb-garamond";
      category = "serif";
      note = "Classic Garamond revival for long reading";
    };
    gelasio = {
      name = "Gelasio";
      family = "Gelasio";
      package = "gelasio";
      category = "serif";
      note = "Metric-compatible with Georgia";
    };
    lora = {
      name = "Lora";
      family = "Lora";
      package = "lora";
      category = "serif";
      note = "Contemporary serif with brushed curves";
    };
    literata = {
      name = "Literata";
      family = "Literata";
      package = "literata";
      category = "serif";
      note = "Google Play Books' reading face";
    };
    crimson-pro = {
      name = "Crimson Pro";
      family = "Crimson Pro";
      package = "crimson-pro";
      category = "serif";
      note = "Old-style book face";
    };
    roboto-serif = {
      name = "Roboto Serif";
      family = "Roboto Serif";
      package = "roboto-serif";
      category = "serif";
      note = "Roboto's serif companion, for interfaces and reading (large: about 80 MB)";
    };

    # Emoji -------------------------------------------------------------------
    noto-color-emoji = {
      name = "Noto Color Emoji";
      family = "Noto Color Emoji";
      package = "noto-fonts-color-emoji";
      category = "emoji";
      note = "Rot's default: complete, colour bitmaps every toolkit renders";
    };
    noto-emoji = {
      name = "Noto Emoji";
      family = "Noto Emoji";
      package = "noto-fonts-monochrome-emoji";
      category = "emoji";
      note = "Monochrome outlines that take the text colour";
    };
    openmoji = {
      name = "OpenMoji";
      family = "OpenMoji Color";
      package = "openmoji-color";
      category = "emoji";
      note = "Open, hand-drawn line style (about 45 MB)";
    };
  };
}
