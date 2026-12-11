# How each desktop profile carries the appearance to every toolkit: one row
# per catalog desktop, read by modules/appearance (and checked there) and
# rendered as the matrix in docs/theming.md.
#
#   gtk3        where GTK 3 reads theme, icons, cursor and fonts
#   gtk4        where GTK 4 applications without libadwaita read them
#   libadwaita  the Settings portal backend that publishes color-scheme and
#               accent-color to libadwaita (and Qt 6.5+, Electron, Firefox)
#   accent      what libadwaita's accent becomes: "named" (the nearest of
#               GNOME's nine), "theme" (the GTK theme's accent colour, exact),
#               "scheme" (the KDE colour scheme's accent, exact), "none"
#   qt          the Qt 5/6 platform theme: "gtk3" (QT_QPA_PLATFORMTHEME=gtk3,
#               palette, icons and fonts from GTK), "kde" (Plasma's
#               integration, kdeglobals), "lxqt" (lxqt-qtplugin, lxqt.conf),
#               "none"
#   cursor      cursor theme name (size 24 everywhere)
#   cursorVia   where the cursor theme is set
#   icons       where the icon theme is set
#   fonts       where the interface and monospace fonts are set
#   terminal    { app; colors; via; }: the profile's terminal; `colors` is
#               "palette" (all 16 ANSI colours, cursor and selection from the
#               palette), "libadwaita" (follows dark/light and the accent,
#               fixed colours) or "console" (the Linux console palette)
#   fontSize    the desktop's native interface size in points, the default of
#               rot.appearance.fonts.size
#   defaultFonts  the desktop's native families (themes/fonts.nix ids), the
#               defaults of rot.appearance.fonts; absent: Rot's defaults
#
# Mechanism names are fixed vocabularies (`vocabulary` below), so a row
# cannot name something no module implements. GTK_THEME is never set: it
# forces a stylesheet on libadwaita applications, which then break.
let
  gsettings = "gsettings (org.gnome.desktop.interface)";
  xsettingsd = "XSETTINGS (rot-xsettingsd)";

  wayland =
    portal: terminal:
    {
      gtk3 = gsettings;
      gtk4 = gsettings;
      libadwaita = portal;
      accent = "named";
      qt = "gtk3";
      cursor = "Adwaita";
      cursorVia = "${gsettings}, XCURSOR_THEME";
      icons = gsettings;
      fonts = gsettings;
      fontSize = 10;
    }
    // terminal;

  foot = {
    terminal = {
      app = "foot";
      colors = "palette";
      via = "foot.ini [colors-dark]/[colors-light], switched by signal";
    };
  };

  x11 = {
    gtk3 = xsettingsd;
    gtk4 = xsettingsd;
    libadwaita = "gtk";
    accent = "named";
    qt = "gtk3";
    cursor = "Adwaita";
    cursorVia = "${xsettingsd}, XCURSOR_THEME";
    icons = xsettingsd;
    fonts = xsettingsd;
    terminal = {
      app = "Alacritty";
      colors = "palette";
      via = "alacritty.toml import, live reload";
    };
    fontSize = 10;
  };
in
{
  vocabulary = {
    libadwaita = [
      "gtk"
      "gnome"
      "xapp"
      "kde"
      "none"
    ];
    accent = [
      "named"
      "theme"
      "scheme"
      "none"
    ];
    qt = [
      "gtk3"
      "kde"
      "lxqt"
      "none"
    ];
    terminalColors = [
      "palette"
      "libadwaita"
      "console"
    ];
  };

  desktops = {
    sway = wayland "gtk" foot;
    hyprland = wayland "gtk" foot;
    niri = wayland "gnome" foot;

    i3 = x11;
    awesome = x11;
    bspwm = x11;
    openbox = x11;

    gnome = {
      gtk3 = "${gsettings}; gsd-xsettings for X11 clients";
      gtk4 = gsettings;
      libadwaita = "gnome";
      accent = "named";
      qt = "gtk3";
      cursor = "Adwaita";
      cursorVia = gsettings;
      icons = gsettings;
      fonts = gsettings;
      terminal = {
        app = "GNOME Console";
        colors = "libadwaita";
        via = "libadwaita style (dark/light, accent)";
      };
      fontSize = 11;
      defaultFonts = {
        ui = "adwaita-sans";
        monospace = "adwaita-mono";
      };
    };

    plasma = {
      gtk3 = "kde-gtk-config (Breeze GTK in the KDE colour scheme)";
      gtk4 = "kde-gtk-config";
      libadwaita = "kde";
      accent = "scheme";
      qt = "kde";
      cursor = "breeze_cursors";
      cursorVia = "kcminputrc (Look-and-Feel), mirrored to GTK by kde-gtk-config";
      icons = "kdeglobals (Look-and-Feel)";
      fonts = "kdeglobals (/etc/xdg)";
      terminal = {
        app = "Konsole";
        colors = "palette";
        via = "Rot Dark/Rot Light profiles, synced with the colour scheme";
      };
      fontSize = 10;
      defaultFonts = {
        ui = "noto-sans";
        monospace = "hack";
        serif = "noto-serif";
      };
    };

    xfce = {
      gtk3 = "xfconf xsettings (xfsettingsd)";
      gtk4 = "xfconf xsettings (xfsettingsd)";
      libadwaita = "xapp";
      accent = "theme";
      qt = "gtk3";
      cursor = "Adwaita";
      cursorVia = "${gsettings}, XCURSOR_THEME";
      icons = "xfconf xsettings";
      fonts = "xfconf xsettings";
      terminal = {
        app = "Xfce Terminal";
        colors = "palette";
        via = "xfconf channel xfce4-terminal";
      };
      fontSize = 10;
    };

    mate = {
      gtk3 = "org.mate.interface (mate-settings-daemon XSETTINGS)";
      gtk4 = "mate-settings-daemon XSETTINGS";
      libadwaita = "gtk";
      accent = "named";
      qt = "gtk3";
      cursor = "Adwaita";
      cursorVia = "${gsettings}, XCURSOR_THEME";
      icons = "org.mate.interface";
      fonts = "org.mate.interface";
      terminal = {
        app = "MATE Terminal";
        colors = "palette";
        via = "dconf profile org.mate.terminal.profile (default)";
      };
      fontSize = 10;
    };

    cinnamon = {
      gtk3 = "org.cinnamon.desktop.interface (cinnamon-settings-daemon XSETTINGS)";
      gtk4 = "cinnamon-settings-daemon XSETTINGS";
      libadwaita = "xapp";
      accent = "theme";
      qt = "gtk3";
      cursor = "Adwaita";
      cursorVia = "${gsettings}, XCURSOR_THEME";
      icons = "org.cinnamon.desktop.interface";
      fonts = "org.cinnamon.desktop.interface";
      terminal = {
        app = "GNOME Terminal";
        colors = "palette";
        via = "dconf profile org.gnome.Terminal.Legacy.Profile (default)";
      };
      fontSize = 10;
    };

    lxqt = {
      gtk3 = "gtk-3.0/settings.ini (/etc/xdg, user file on switch)";
      gtk4 = "gtk-4.0/settings.ini (/etc/xdg, user file on switch)";
      libadwaita = "gtk";
      accent = "named";
      qt = "lxqt";
      cursor = "Adwaita";
      cursorVia = "${gsettings}, XCURSOR_THEME";
      icons = "lxqt.conf";
      fonts = "lxqt.conf, gtk settings.ini";
      terminal = {
        app = "QTerminal";
        colors = "palette";
        via = "qterminal.ini colour scheme Rot-Dark/Rot-Light";
      };
      fontSize = 10;
    };

    console = {
      gtk3 = "none";
      gtk4 = "none";
      libadwaita = "none";
      accent = "none";
      qt = "none";
      cursor = "none";
      cursorVia = "none";
      icons = "none";
      fonts = "none";
      terminal = {
        app = "Linux console";
        colors = "console";
        via = "console.colors";
      };
      fontSize = 10;
    };
  };
}
