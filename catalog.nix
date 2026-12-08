# Rot catalog: desktop profiles, application groups, appearance presets and
# known machine profiles, with the metadata the installer shows.
#
# This file is plain data. Each entry names the module that implements it;
# `lib/catalog.nix` projects only the serializable fields into the installer
# JSON, so module paths and package references never reach the installer
# image closure.
#
# The catalog is a convenience, not an allowlist: anything in Nixpkgs can be
# added with ordinary NixOS options (environment.systemPackages, programs.*,
# services.*).
let
  allSystems = [
    "x86_64-linux"
    "aarch64-linux"
  ];
in
{
  schema = 1;

  # Installer categories, in display order.
  categories = [
    {
      id = "essentials";
      name = "Everyday applications";
    }
    {
      id = "office";
      name = "Office";
    }
    {
      id = "system";
      name = "System and devices";
    }
    {
      id = "development";
      name = "Development and execution environments";
    }
    {
      id = "software";
      name = "Additional software sources";
    }
    {
      id = "leisure";
      name = "Games, creative work and communication";
    }
    {
      id = "appearance";
      name = "Appearance";
    }
  ];

  # Desktop profiles.
  #
  #   preset        lean    : small window-manager profile; Rot supplies the
  #                           capabilities the window manager lacks.
  #                 full    : complete desktop environment; native defaults kept.
  #                 console : no graphical session.
  #   session       the upstream session ID (services.displayManager.defaultSession).
  #   login         greetd (tuigreet), sddm, gdm, lightdm, or none.
  #   provides      groups already supplied natively, with the native program
  #                 names shown in the installer.
  #   protected     native components the desktop requires; shown, never
  #                 offered as removable.
  desktops = {
    sway = {
      name = "Sway";
      description = "Tiling Wayland compositor with a complete, lean Rot session: swaybar, foot, fuzzel, mako, swaylock and swayidle.";
      module = ./modules/desktops/sway.nix;
      preset = "lean";
      display = "wayland";
      session = "sway";
      login = "greetd";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "Sway, swaybar and the status bar"
        "foot terminal"
        "fuzzel launcher"
        "mako notifications"
        "swaylock and swayidle"
        "PipeWire audio"
        "Network, audio, display and power controls"
      ];
    };

    console = {
      name = "Console only";
      description = "No graphical session. Networking, Nix tools, an editor, diagnostics and local help.";
      module = ./modules/desktops/console.nix;
      preset = "console";
      display = "none";
      session = null;
      login = "none";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "Console login"
        "NetworkManager (nmtui)"
      ];
    };

    plasma = {
      name = "KDE Plasma";
      description = "Full KDE Plasma 6 desktop on Wayland with native KDE applications.";
      module = ./modules/desktops/plasma.nix;
      preset = "full";
      display = "wayland";
      session = "plasma";
      login = "sddm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = {
        files = "Dolphin and Ark";
        viewers = "Okular and Gwenview";
        media = "Elisa (Rot adds Haruna for video)";
        desktop-tools = "System Settings, KInfoCenter and System Monitor";
        communications = "KMail and Kontact";
      };
      protected = [
        "Plasma shell and KWin"
        "System Settings and KInfoCenter"
        "Konsole"
        "Discover is not installed; software comes from Nix"
      ];
    };

    gnome = {
      name = "GNOME";
      description = "Full GNOME desktop on Wayland with native GNOME applications.";
      module = ./modules/desktops/gnome.nix;
      preset = "full";
      display = "wayland";
      session = "gnome";
      login = "gdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = {
        files = "Files (Nautilus, with built-in archive support)";
        viewers = "Papers and Image Viewer (Loupe)";
        media = "Showtime, Decibels and Music";
        desktop-tools = "Disks, System Monitor, Disk Usage Analyzer and Logs";
      };
      protected = [
        "GNOME Shell and Settings"
        "Console (terminal)"
        "Files (Nautilus): GNOME's file chooser depends on it"
      ];
    };

    xfce = {
      name = "Xfce";
      description = "Full Xfce desktop on X11 with native Xfce applications.";
      module = ./modules/desktops/xfce.nix;
      preset = "full";
      display = "x11";
      session = "xfce";
      login = "lightdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = {
        files = "Thunar (Rot adds the archive and volume plugins)";
        viewers = "Ristretto (Rot adds Zathura for documents)";
        media = "Parole";
        desktop-tools = "Task Manager and power manager";
      };
      protected = [
        "Xfce panel, window manager, session and settings"
        "Xfce Terminal"
        "Thunar"
      ];
    };

    lxqt = {
      name = "LXQt";
      description = "Lightweight Qt desktop on X11 with native LXQt applications.";
      module = ./modules/desktops/lxqt.nix;
      preset = "full";
      display = "x11";
      session = "lxqt";
      login = "sddm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = {
        files = "PCManFM-Qt and LXQt Archiver";
        viewers = "LXImage-Qt (Rot adds Zathura for documents)";
        desktop-tools = "LXQt Admin and Qps";
      };
      protected = [
        "LXQt panel, session and configuration center"
        "PCManFM-Qt"
        "QTerminal"
      ];
    };

    mate = {
      name = "MATE";
      description = "Traditional MATE desktop on X11 with native MATE applications.";
      module = ./modules/desktops/mate.nix;
      preset = "full";
      display = "x11";
      session = "mate";
      login = "lightdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = {
        files = "Caja and Engrampa";
        viewers = "Atril and Eye of MATE";
        desktop-tools = "MATE System Monitor and power manager";
      };
      protected = [
        "MATE panel, Marco, session and Control Center"
        "Caja"
        "MATE Terminal"
      ];
    };

    cinnamon = {
      name = "Cinnamon";
      description = "Cinnamon desktop on X11 with native applications.";
      module = ./modules/desktops/cinnamon.nix;
      preset = "full";
      display = "x11";
      session = "cinnamon";
      login = "lightdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = {
        files = "Nemo and File Roller";
        viewers = "Xreader, Xviewer, Pix and Xepub";
        media = "Celluloid";
        desktop-tools = "Disks";
      };
      protected = [
        "Cinnamon shell, Muffin and System Settings"
        "Nemo"
        "GNOME Terminal"
      ];
    };

    i3 = {
      name = "i3";
      description = "Tiling X11 window manager with a lean Rot session: i3bar, Alacritty, rofi, dunst and i3lock.";
      module = ./modules/desktops/i3.nix;
      preset = "lean";
      display = "x11";
      session = "none+i3";
      login = "lightdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "i3, i3bar and the status bar"
        "Terminal, launcher, notifications and locking"
        "Network, audio, display and power controls"
      ];
    };

    hyprland = {
      name = "Hyprland";
      description = "Dynamic tiling Wayland compositor with a lean Rot session.";
      module = ./modules/desktops/hyprland.nix;
      preset = "lean";
      display = "wayland";
      session = "hyprland";
      login = "greetd";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "Hyprland and the status bar"
        "Terminal, launcher, notifications and locking"
        "Network, audio, display and power controls"
      ];
    };

    niri = {
      name = "niri";
      description = "Scrollable tiling Wayland compositor with a lean Rot session.";
      module = ./modules/desktops/niri.nix;
      preset = "lean";
      display = "wayland";
      session = "niri";
      login = "greetd";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "niri and the status bar"
        "Terminal, launcher, notifications and locking"
        "Network, audio, display and power controls"
      ];
    };

    awesome = {
      name = "awesome";
      description = "Programmable X11 window manager with a lean Rot session.";
      module = ./modules/desktops/awesome.nix;
      preset = "lean";
      display = "x11";
      session = "none+awesome";
      login = "lightdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "awesome and its wibar"
        "Terminal, launcher, notifications and locking"
        "Network, audio, display and power controls"
      ];
    };

    bspwm = {
      name = "bspwm";
      description = "Binary space partitioning X11 window manager with sxhkd and a lean Rot session.";
      module = ./modules/desktops/bspwm.nix;
      preset = "lean";
      display = "x11";
      session = "none+bspwm";
      login = "lightdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "bspwm, sxhkd and the status bar"
        "Terminal, launcher, notifications and locking"
        "Network, audio, display and power controls"
      ];
    };

    openbox = {
      name = "Openbox";
      description = "Stacking X11 window manager with a panel and a lean Rot session.";
      module = ./modules/desktops/openbox.nix;
      preset = "lean";
      display = "x11";
      session = "none+openbox";
      login = "lightdm";
      platforms = allSystems;
      themes = [
        "rot-minimal"
        "rot-contrast"
        "native"
      ];
      defaultTheme = "rot-minimal";
      provides = { };
      protected = [
        "Openbox and its panel"
        "Terminal, launcher, notifications and locking"
        "Network, audio, display and power controls"
      ];
    };
  };

  # Application groups.
  #
  #   defaults     automatic selection per desktop preset.
  #   graphical    needs a graphical session (not applicable to console).
  #   platforms    CPU architectures where the group's packages exist.
  #   hardware     detected-hardware keys that make the installer suggest it.
  #   notes        per-architecture limitations shown by the installer.
  groups = {
    web = {
      name = "Web browser";
      description = "Firefox with URL and HTML associations.";
      category = "essentials";
      module = ./modules/groups/web.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = true;
        full = true;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    files = {
      name = "Files";
      description = "File manager, archive handling, trash and removable-media integration.";
      category = "essentials";
      module = ./modules/groups/files.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = true;
        full = true;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    viewers = {
      name = "Document and image viewers";
      description = "PDF/document and image viewing with file associations.";
      category = "essentials";
      module = ./modules/groups/viewers.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = true;
        full = true;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    media = {
      name = "Audio and video playback";
      description = "Basic audio and video playback with file associations.";
      category = "essentials";
      module = ./modules/groups/media.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = true;
        full = true;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    office = {
      name = "Office suite";
      description = "Word processing, spreadsheets and presentations (LibreOffice).";
      category = "office";
      module = ./modules/groups/office.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = true;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    desktop-tools = {
      name = "Desktop tools";
      description = "Additional graphical settings, disk, Bluetooth and device utilities.";
      category = "system";
      module = ./modules/groups/desktop-tools.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = true;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    print-scan = {
      name = "Printing and scanning";
      description = "CUPS printing with network discovery and SANE scanning.";
      category = "system";
      module = ./modules/groups/print-scan.nix;
      graphical = false;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [
        "printer"
        "scanner"
      ];
      notes = { };
    };

    development = {
      name = "Development";
      description = "Git, direnv with nix-direnv, editor tooling and project-shell templates. Language toolchains stay in project shells.";
      category = "development";
      module = ./modules/groups/development.nix;
      graphical = false;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    containers = {
      name = "Containers";
      description = "Rootless Podman with Docker-compatible CLI and Distrobox.";
      category = "development";
      module = ./modules/groups/containers.nix;
      graphical = false;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = {
        aarch64-linux = "Containers run ARM64 images; x86-64 images are not emulated.";
      };
    };

    foreign-packages = {
      name = "Packages from other distributions";
      description = "Declarative Arch (with AUR), Debian, Ubuntu, Fedora, openSUSE, Alpine and Void packages in managed Distrobox containers, exported to your launcher and PATH.";
      category = "software";
      module = ./modules/groups/foreign-packages.nix;
      graphical = false;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = {
        aarch64-linux = "Only distributions that publish ARM64 images are offered; AUR packages must support aarch64.";
      };
    };

    virtual-machines = {
      name = "Virtual machines";
      description = "libvirt with QEMU/KVM and virt-manager on graphical desktops.";
      category = "development";
      module = ./modules/groups/virtual-machines.nix;
      graphical = false;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ "virtualization" ];
      notes = {
        aarch64-linux = "Guests must be ARM64. Apple Silicon KVM does not run x86-64 guests natively.";
      };
    };

    gaming = {
      name = "Gaming";
      description = "Steam with Proton, GameMode and MangoHud on x86-64; native Vulkan tooling and GameMode on ARM64.";
      category = "leisure";
      module = ./modules/groups/gaming.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = {
        aarch64-linux = "Steam and most commercial games are x86-64 only. This group installs native tools; x86 translation is the separate x86-translation group.";
      };
    };

    x86-translation = {
      name = "x86-64 translation";
      description = "FEX and muvm for running selected x86-64 programs on Apple Silicon.";
      category = "leisure";
      module = ./modules/groups/x86-translation.nix;
      graphical = false;
      platforms = [ "aarch64-linux" ];
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = {
        aarch64-linux = "Translation is slower than native code and not every program works. Apple Silicon uses 16K pages; muvm provides a 4K-page environment.";
      };
    };

    flatpak = {
      name = "Flatpak";
      description = "Flatpak with the Flathub remote. Flatpak applications keep their own updates and data.";
      category = "software";
      module = ./modules/groups/flatpak.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = {
        aarch64-linux = "Only applications published for ARM64 are available.";
      };
    };

    appimage = {
      name = "AppImage";
      description = "Run AppImage files directly through appimage-run and binfmt registration.";
      category = "software";
      module = ./modules/groups/appimage.nix;
      graphical = false;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = {
        aarch64-linux = "Only ARM64 AppImages run; x86-64 AppImages are not emulated.";
      };
    };

    creative = {
      name = "Creative applications";
      description = "GIMP, Inkscape and Audacity.";
      category = "leisure";
      module = ./modules/groups/creative.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    communications = {
      name = "Communication";
      description = "Thunderbird for mail and calendars.";
      category = "leisure";
      module = ./modules/groups/communications.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };

    appearance-extras = {
      name = "Appearance extras";
      description = "Additional icon themes, cursor themes and font families.";
      category = "appearance";
      module = ./modules/groups/appearance-extras.nix;
      graphical = true;
      platforms = allSystems;
      defaults = {
        lean = false;
        full = false;
        console = false;
      };
      hardware = [ ];
      notes = { };
    };
  };

  # Appearance presets. `desktops = null` means every graphical profile.
  themes = {
    rot-minimal = {
      name = "Rot Minimal";
      description = "Black, white and gray. Thin borders, plain backgrounds, Rot icons over Papirus.";
      kind = "default";
      modes = [
        "dark"
        "light"
      ];
      desktops = null;
    };
    rot-contrast = {
      name = "Rot Contrast";
      description = "Rot Minimal with stronger separators and unfocused borders for low-contrast displays.";
      kind = "extra";
      modes = [
        "dark"
        "light"
      ];
      desktops = null;
    };
    native = {
      name = "Native";
      description = "The desktop's original appearance and icons.";
      kind = "native";
      modes = [
        "dark"
        "light"
      ];
      desktops = null;
    };
  };

  # Known machine profiles. The installer matches `match` against Linux
  # identification data (device-tree compatible strings on Apple Silicon,
  # DMI product names elsewhere). Detection alone is not proof of support.
  machines = {
    apple-j293 = {
      name = "MacBook Pro (13-inch, M1, 2020)";
      platform = "apple-silicon";
      match.compatible = "apple,j293";
      laptop = true;
      internalDisplay = {
        name = "eDP-1";
        scale = 2.0;
      };
      touchBar = true;
      notes = "Touch Bar is driven by tiny-dfr. Speakers use the Asahi DSP chain with speakersafetyd.";
    };
    apple-j313 = {
      name = "MacBook Air (M1, 2020)";
      platform = "apple-silicon";
      match.compatible = "apple,j313";
      laptop = true;
      internalDisplay = {
        name = "eDP-1";
        scale = 2.0;
      };
      touchBar = false;
      notes = "Speakers use the Asahi DSP chain with speakersafetyd.";
    };
    apple-j274 = {
      name = "Mac mini (M1, 2020)";
      platform = "apple-silicon";
      match.compatible = "apple,j274";
      laptop = false;
      internalDisplay = null;
      touchBar = false;
      notes = "HDMI output depends on the monitor; some monitors need m1n1 display options.";
    };
    apple-j314s = {
      name = "MacBook Pro (14-inch, M1 Pro, 2021)";
      platform = "apple-silicon";
      match.compatible = "apple,j314s";
      laptop = true;
      internalDisplay = {
        name = "eDP-1";
        scale = 2.0;
      };
      touchBar = false;
      notes = "The display notch area is hidden by default.";
    };
    apple-j316s = {
      name = "MacBook Pro (16-inch, M1 Pro, 2021)";
      platform = "apple-silicon";
      match.compatible = "apple,j316s";
      laptop = true;
      internalDisplay = {
        name = "eDP-1";
        scale = 2.0;
      };
      touchBar = false;
      notes = "The display notch area is hidden by default.";
    };
    generic-pc = {
      name = "Generic x86-64 UEFI PC";
      platform = "pc";
      match = { };
      laptop = false;
      internalDisplay = null;
      touchBar = false;
      notes = "Standard firmware and drivers from Nixpkgs. Special drivers are offered only for precisely identified GPUs.";
    };
  };
}
