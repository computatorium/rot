# Rot option declarations and the catalog-derived defaults and assertions.
#
# Rot options carry distribution policy only: which desktop profile, which
# application groups, which appearance, and a few hardware choices that
# bundle several upstream options. Everything else is ordinary NixOS.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    mkOption
    types
    literalExpression
    ;

  catalog = import ../catalog.nix;
  fontCatalog = import ../themes/fonts.nix;
  toolkits = import ../themes/toolkits.nix;
  cfg = config.rot;

  # pkgs.stdenv.hostPlatform, unlike config.nixpkgs.hostPlatform, is also
  # defined when a plain nixosSystem call sets only the legacy `system`.
  system = pkgs.stdenv.hostPlatform.system;
  supportedSystem = builtins.elem system [
    "x86_64-linux"
    "aarch64-linux"
  ];
  desktop = catalog.desktops.${cfg.desktop};
  graphical = desktop.preset != "console";

  groupApplicable =
    g: builtins.elem system g.platforms && (!g.graphical || graphical);

  groupDefault =
    id:
    let
      g = catalog.groups.${id};
    in
    (g.defaults.${desktop.preset} or false) && groupApplicable g;

  themeApplicable =
    id:
    let
      t = catalog.themes.${id};
    in
    builtins.elem id desktop.themes && (t.desktops == null || builtins.elem cfg.desktop t.desktops);

  groupOption =
    id: g:
    {
      enable = mkOption {
        type = types.bool;
        default = groupDefault id;
        defaultText = literalExpression "catalog default for the selected desktop preset (${
          lib.concatStringsSep ", " (lib.mapAttrsToList (p: v: "${p}: ${lib.boolToString v}") g.defaults)
        })";
        description = ''
          ${g.name}: ${g.description}

          The default follows the selected desktop's preset; setting this
          option explicitly keeps the choice when the desktop changes.
          Disabling a group removes its contributions while shared required
          components stay.
        '';
      };
    };

  displayType = types.submodule {
    options = {
      name = mkOption {
        type = types.str;
        example = "eDP-1";
        description = "Connector name of the built-in panel.";
      };
      scale = mkOption {
        type = types.numbers.positive;
        example = 2.0;
        description = "Default output scale for the built-in panel in window-manager profiles.";
      };
    };
  };
in
{
  options.rot = {
    release = mkOption {
      type = types.attrs;
      readOnly = true;
      description = "Release metadata of the Rot source this system was built from.";
    };

    catalogJson = mkOption {
      type = types.str;
      readOnly = true;
      internal = true;
      description = ''
        The serializable catalog projection (`rot.lib.catalogJson`), set by
        `nixosModules.default` and installed as /etc/rot/catalog.json so the
        `rot` command can list and validate desktops, groups, themes and
        machines without evaluating Nix.
      '';
    };

    platform = mkOption {
      type = types.enum [
        "pc"
        "apple-silicon"
        "vm"
      ];
      default = if pkgs.stdenv.hostPlatform.isAarch64 then "apple-silicon" else "pc";
      defaultText = lib.literalMD ''
        `"apple-silicon"` when the host platform is aarch64-linux (ARM64
        virtual machines set `"vm"`), otherwise `"pc"`
      '';
      description = ''
        Hardware platform. `pc` is an x86-64 UEFI PC; `apple-silicon` is an
        Apple Silicon Mac booted through the Asahi m1n1/U-Boot chain; `vm` is
        a UEFI virtual machine on x86-64 or ARM64 (QEMU/KVM, UTM, Apple
        Virtualization, virt-manager, GNOME Boxes, VirtualBox), with virtio
        drivers and guest agents instead of firmware and microcode
        (docs/vm.md). `nixos-rebuild build-vm` of any Rot host uses `vm`.
      '';
    };

    host = {
      name = mkOption {
        type = types.str;
        default = config.networking.hostName;
        defaultText = literalExpression "config.networking.hostName";
        description = "Attribute name of this host under `nixosConfigurations` in the host flake.";
      };
      flake = mkOption {
        type = types.str;
        default = "/etc/nixos";
        description = "Directory of the host flake that `rot` edits, builds and updates.";
      };
      input = mkOption {
        type = types.str;
        default = "rot";
        description = "Name of the host flake input that follows the Rot release; `rot update` updates only this input.";
      };
      source = mkOption {
        type = types.nullOr types.path;
        default = null;
        description = ''
          Store path of the evaluated host flake source (including its
          lockfile). When set, it is referenced from each generation as
          `rot/host-source`, so the exact nonsecret source stays with the
          closure it produced, and its rot.json (if any) is the default
          `rot.settingsFile`. `rot.lib.mkSystem` sets it from `hostSource`;
          in a plain `nixpkgs.lib.nixosSystem` flake set it to
          `self.outPath`. Never put secrets in the host flake directory.
        '';
      };
    };

    desktop = mkOption {
      type = types.enum (builtins.attrNames catalog.desktops);
      default = "sway";
      description = ''
        Desktop profile. Exactly one profile is installed by Rot; further
        sessions can be added with ordinary NixOS options.
      '';
    };

    groups = lib.mapAttrs groupOption catalog.groups;

    appearance = {
      theme = mkOption {
        type = types.enum (builtins.attrNames catalog.themes);
        default = desktop.defaultTheme;
        defaultText = literalExpression "the desktop profile's default theme";
        description = ''
          Appearance preset. `rot` styles the desktop, its bars, launcher,
          notifications, lock screen, terminal, GTK and Qt applications in
          the colours of `rot.appearance.palette` and
          `rot.appearance.accent`; `native` keeps the desktop's original
          appearance and icons.
        '';
      };
      palette = mkOption {
        type = types.str;
        default = "rot-minimal";
        example = "gruvbox-hard";
        description = ''
          Colour palette of the `rot` theme: `rot-minimal` (black, white and
          gray), `rot-contrast`, or any base16 scheme of tinted-theming and a
          few base24 schemes, by id (`rot theme list`,
          /etc/rot/palettes.json). Palettes with a dark and a light variant
          switch with `rot theme light|dark`; for the others
          `rot.appearance.mode` must be the palette's variant.
        '';
      };
      accent = mkOption {
        type = types.str;
        default = "palette";
        example = "#3584e4";
        description = ''
          Accent colour of the `rot` theme: focused window borders, active
          workspaces, selections, the terminal cursor and selection, GTK and
          Qt accents. `palette` uses the palette's own accent (white or
          black for `rot-minimal`, base0D for base16 schemes); otherwise a
          named accent (blue, teal, green, yellow, orange, red, pink,
          purple, slate) or any `"#rrggbb"` colour. Text on the accent is
          black or white, whichever is readable.
        '';
      };
      mode = mkOption {
        type = types.enum [
          "dark"
          "light"
        ];
        default = "dark";
        description = ''
          Default mode for new sessions, the login screen and the boot splash.
          Users switch their own sessions with `rot theme` without a rebuild
          when the palette has both variants.
        '';
      };
      fonts =
        let
          fontOption =
            category: what:
            mkOption {
              type = types.enum (
                builtins.attrNames (lib.filterAttrs (_: f: f.category == category) fontCatalog.fonts)
              );
              default = toolkits.desktops.${cfg.desktop}.defaultFonts.${category} or fontCatalog.defaults.${category};
              defaultText = literalExpression "the desktop's own font, else ${builtins.toJSON fontCatalog.defaults.${category}}";
              description = ''
                ${what} from Rot's font catalog (`rot theme fonts`,
                docs/fonts.md); its package is installed and it becomes the
                fontconfig default and the desktop's own setting, with
                either theme. Defaults: the desktop's own fonts (GNOME:
                Adwaita Sans and Adwaita Mono; Plasma: Noto Sans, Hack and
                Noto Serif), elsewhere Inter, JetBrains Mono, DejaVu Serif
                and Noto Color Emoji.
              '';
            };
        in
        {
          ui = fontOption "ui" "Interface font: menus, bars, dialogs, the sans-serif default";
          monospace = fontOption "monospace" "Monospace font: terminals, editors, the monospace default";
          serif = fontOption "serif" "Serif font: the serif default of documents and web pages";
          emoji = fontOption "emoji" "Colour or monochrome emoji font";
          size = mkOption {
            type = types.ints.between fontCatalog.sizes.min fontCatalog.sizes.max;
            default = toolkits.desktops.${cfg.desktop}.fontSize;
            defaultText = literalExpression "the desktop's native size: 11 for GNOME, 10 elsewhere";
            description = ''
              Interface and monospace font size in points. Bars, menus and
              tray icons of the window-manager profiles grow with it.
            '';
          };
          coverage = mkOption {
            type = types.enum [
              "auto"
              "basic"
              "full"
            ];
            default = "auto";
            description = ''
              Fallback fonts for other scripts. `basic`: DejaVu (Latin,
              Greek, Cyrillic, Arabic, Hebrew, Armenian, Georgian, symbols).
              `full`: also Noto Sans and Serif for every other script and
              Noto Sans CJK. `auto`: `basic`, plus Noto for the scripts and
              Noto Sans CJK for the languages of i18n.defaultLocale,
              i18n.extraLocaleSettings and i18n.extraLocales.
            '';
          };
        };
    };

    boot = {
      splash = mkOption {
        type = types.bool;
        default = true;
        description = "Show the Rot Plymouth splash. Text boot is used when disabled or when graphics are unavailable.";
      };
      safeGraphics = mkOption {
        type = types.bool;
        default = cfg.platform == "pc";
        defaultText = literalExpression ''config.rot.platform == "pc"'';
        description = ''
          Add a "safe graphics" entry to the systemd-boot menu: the current
          generation with `nomodeset`, which keeps the firmware framebuffer
          instead of loading GPU drivers. It shares the generation's kernel
          and initrd, so it costs one small file on the ESP.
        '';
      };
    };

    hardware = {
      machine = mkOption {
        type = types.nullOr (types.enum (builtins.attrNames catalog.machines));
        default = null;
        description = "Known machine profile chosen at installation.";
      };
      laptop = mkOption {
        type = types.bool;
        default = false;
        description = "Enable laptop power management: power profiles, battery reporting and lid handling.";
      };
      nvidia = mkOption {
        type = types.enum [
          "none"
          "open"
          "proprietary"
        ];
        default = "none";
        description = ''
          NVIDIA driver choice. `none` keeps the upstream default (nouveau).
          `open` uses NVIDIA's open kernel modules (Turing and newer).
          `proprietary` uses the closed kernel module for supported older
          GPUs. The installer offers these only for precisely identified GPUs.
        '';
      };
      internalDisplay = mkOption {
        type = types.nullOr displayType;
        default = null;
        description = ''
          Built-in panel and its default scale in window-manager profiles.
          Full desktops keep their own per-user display settings. Other
          outputs are left at the compositor's default.
        '';
      };
    };

    cache = {
      substituters = mkOption {
        type = types.listOf types.str;
        default = cfg.release.cache.substituters or [ ];
        defaultText = literalExpression "release cache substituters";
        description = "Additional binary caches carrying Rot packages.";
      };
      trustedPublicKeys = mkOption {
        type = types.listOf types.str;
        default = cfg.release.cache.trustedPublicKeys or [ ];
        defaultText = literalExpression "release cache keys";
        description = "Public keys for `rot.cache.substituters`.";
      };
    };

    packages = mkOption {
      type = types.lazyAttrsOf types.package;
      readOnly = true;
      internal = true;
      description = "Rot packages built from this source for the host's package set.";
    };

    installer.enable = mkOption {
      type = types.bool;
      default = false;
      internal = true;
      description = ''
        Set by the installer images. The image keeps Rot's package set, Nix
        configuration and platform kernel/firmware integration but provides
        its own boot loader (ISO), no desktop session, no management state.
      '';
    };

    installer.firstBoot = mkOption {
      type = types.bool;
      default = false;
      internal = true;
      description = ''
        Set by preinstalled images (images/firstboot.nix): this generation
        starts in multi-user.target and runs `rot-install --firstboot` on
        tty1, which writes the host's own configuration and switches to it.
      '';
    };

    session = {
      themeApply = mkOption {
        type = types.nullOr types.package;
        default = null;
        internal = true;
        description = ''
          Program installed as /etc/rot/theme-apply. Called by `rot theme`
          with `dark` or `light` inside the user's session; it applies the
          active desktop's native settings and reload mechanism.
        '';
      };
    };
  };

  config = {
    assertions =
      [
        {
          assertion = supportedSystem;
          message = "Rot supports x86-64 UEFI PCs (nixpkgs.hostPlatform = \"x86_64-linux\", rot.platform = \"pc\"), Apple Silicon Macs (\"aarch64-linux\", rot.platform = \"apple-silicon\") and virtual machines on either (rot.platform = \"vm\"); this configuration's nixpkgs.hostPlatform is ${system}.";
        }
        {
          assertion = builtins.elem system desktop.platforms;
          message = "rot.desktop = \"${cfg.desktop}\" is not available on ${system}.";
        }
        {
          assertion = themeApplicable cfg.appearance.theme;
          message = "rot.appearance.theme = \"${cfg.appearance.theme}\" is not offered for the ${desktop.name} profile (available: ${lib.concatStringsSep ", " desktop.themes}).";
        }
        {
          assertion = supportedSystem -> cfg.platform == "apple-silicon" -> system == "aarch64-linux";
          message = "rot.platform = \"apple-silicon\" requires nixpkgs.hostPlatform = \"aarch64-linux\".";
        }
        {
          assertion = supportedSystem -> cfg.platform == "pc" -> system == "x86_64-linux";
          message = "rot.platform = \"pc\" targets x86-64 UEFI PCs; use nixpkgs.hostPlatform = \"x86_64-linux\".";
        }
        {
          assertion = cfg.hardware.nvidia != "none" -> system == "x86_64-linux";
          message = "rot.hardware.nvidia is only supported on x86-64 PCs.";
        }
        {
          assertion =
            cfg.hardware.machine == null
            || catalog.machines.${cfg.hardware.machine}.platform == cfg.platform;
          message = "rot.hardware.machine = \"${toString cfg.hardware.machine}\" belongs to a different platform than rot.platform = \"${cfg.platform}\".";
        }
      ]
      ++ lib.mapAttrsToList (id: g: {
        assertion = cfg.groups.${id}.enable -> groupApplicable g;
        message =
          if !(builtins.elem system g.platforms) then
            "rot.groups.${id} (${g.name}) is not available on ${system}."
          else
            "rot.groups.${id} (${g.name}) needs a graphical desktop; rot.desktop = \"console\". Choose a graphical desktop or disable the group.";
      }) catalog.groups;
  };
}
