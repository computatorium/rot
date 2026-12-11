# Openbox: stacking X11 window manager with a tint2 panel.
#
# The shared lean X11 session (common/lean-x11.nix) provides LightDM, the
# terminal, launcher, notifications, locking, screenshots, portals and the
# theme mechanism. This module adds the Openbox session, the generated key
# bindings and root menu, the tint2 panel and the theme files
#
#   ~/.local/state/rot/theme/openbox-rc.xml   rc.xml: theme, fonts, mouse
#   ~/.local/state/rot/theme/tint2rc          panel
#
# The Openbox decoration theme is the openbox-3 theme shipped in
# rot-gtk-theme under the GTK theme's name (Rot-Dark, ...); the
# native theme uses Openbox's stock Clearlooks.
#
# The upstream services.xserver.windowManager.openbox module is not used: it
# starts openbox-session, whose autostart runs every XDG autostart entry and
# would start a second network applet, polkit agent and keyring next to the
# systemd user services of the lean session. This module starts openbox
# itself with the Rot rc.xml (a personal ~/.config/openbox/rc.xml takes its
# place) and the panel as a user service once Openbox is up. `rot theme`
# retargets the link, runs `openbox --reconfigure` and sends tint2 SIGUSR1,
# which makes it re-read its configuration.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    attrNames
    attrValues
    concatMapStrings
    concatStrings
    escapeXML
    mkIf
    optionalString
    ;

  cfg = config.rot;
  c = cfg.session.x11.commands;
  laptop = cfg.hardware.laptop;
  ppd = config.services.power-profiles-daemon.enable;
  openbox = pkgs.openbox;
  systemctl = "${config.systemd.package}/bin/systemctl";
  themeLib = import ../../themes/lib.nix { inherit lib pkgs; };
  display = cfg.hardware.internalDisplay;

  # Native renditions replace the tokens with the upstream program's own
  # values; one text serves both modes.
  renderWith =
    values: text:
    builtins.replaceStrings (map (k: "@${k}@") (attrNames values)) (attrValues values) text;

  # --- Key bindings and root menu ---------------------------------------
  execute = command: ''<action name="Execute"><command>${escapeXML command}</command></action>'';
  keybind = key: actions: "  <keybind key=\"${key}\">${actions}</keybind>\n";
  run = key: command: keybind key (execute command);

  # Openbox runs bindings on key press while its passive grab is still
  # active; slop (area selection) needs the keyboard, so wait for release.
  afterRelease = command: "/bin/sh -c 'sleep 0.2; exec ${command}'";

  halfScreen =
    x:
    ''<action name="UnmaximizeFull"/><action name="MoveResizeTo"><x>${x}</x><y>0</y><width>50%</width><height>100%</height></action>'';

  keyboard = ''
    <?xml version="1.0" encoding="UTF-8"?>
    <!-- Rot Openbox key bindings (modules/desktops/openbox.nix), included by
         the Rot rc.xml. The same set as the i3 and Sway profiles where a stacking
         window manager has an equivalent. -->
    <keyboard>
      <chainQuitKey>C-g</chainQuitKey>
    ${
      concatStrings [
        (run "W-Return" c.terminal)
        (run "W-d" c.launcher)
        (optionalString (c.browser != null) (run "W-b" c.browser))
        (optionalString (c.files != null) (run "W-n" c.files))
        (run "W-p" c.displays)
        (run "W-A-l" c.lock)
        (run "W-S-e" c.power)
        (keybind "W-S-c" ''<action name="Reconfigure"/>'')
        (keybind "W-S-r" ''<action name="Reconfigure"/>'')
        (keybind "W-space" ''<action name="ShowMenu"><menu>root-menu</menu></action>'')
        (run "Print" c.screenshotFull)
        (run "S-Print" (afterRelease c.screenshotArea))
        (run "W-S-s" (afterRelease c.screenshotArea))
        (run "C-Print" c.screenshotWindow)
        (run "XF86AudioRaiseVolume" c.volumeUp)
        (run "XF86AudioLowerVolume" c.volumeDown)
        (run "XF86AudioMute" c.volumeMute)
        (run "XF86AudioMicMute" c.micMute)
        (run "XF86MonBrightnessUp" c.brightnessUp)
        (run "XF86MonBrightnessDown" c.brightnessDown)
        (run "XF86AudioPlay" c.mediaPlay)
        (run "XF86AudioPause" c.mediaPlay)
        (run "XF86AudioNext" c.mediaNext)
        (run "XF86AudioPrev" c.mediaPrevious)
        (run "XF86Display" c.displays)
        (keybind "W-S-q" ''<action name="Close"/>'')
        (keybind "W-f" ''<action name="ToggleFullscreen"/>'')
        (keybind "W-Up" ''<action name="ToggleMaximize"/>'')
        (keybind "W-Down" ''<action name="Iconify"/>'')
        (keybind "W-Left" (halfScreen "0"))
        (keybind "W-Right" (halfScreen "-0"))
        (keybind "A-Tab" ''<action name="NextWindow"/>'')
        (keybind "A-S-Tab" ''<action name="PreviousWindow"/>'')
        (concatMapStrings (
          n:
          keybind "W-${toString n}" ''<action name="GoToDesktop"><to>${toString n}</to></action>''
          + keybind "W-S-${toString n}" ''<action name="SendToDesktop"><to>${toString n}</to><follow>no</follow></action>''
        ) (lib.range 1 4))
      ]
    }</keyboard>
  '';

  item = label: command: ''
    <item label="${escapeXML label}">${execute command}</item>
  '';

  # Only programs this system installs.
  menu = ''
    <?xml version="1.0" encoding="UTF-8"?>
    <!-- Rot Openbox root menu (modules/desktops/openbox.nix). A personal
         ~/.config/openbox/menu.xml takes its place. -->
    <openbox_menu xmlns="http://openbox.org/3.4/menu">
    <menu id="root-menu" label="Rot">
    ${
      concatStrings [
        (item "Terminal" c.terminal)
        (item "Applications" c.launcher)
        (optionalString (c.browser != null) (item "Web browser" c.browser))
        (optionalString (c.files != null) (item "Files" c.files))
      ]
    }<separator/>
    ${
      concatStrings [
        (item "Displays" c.displays)
        (item "Network" c.network)
        (item "Sound" c.audio)
      ]
    }<separator/>
    <item label="Reload Openbox"><action name="Reconfigure"/></item>
    ${item "Lock" c.lock}<item label="Log out"><action name="Exit"><prompt>no</prompt></action></item>
    ${item "Power" c.power}</menu>
    </openbox_menu>
  '';

  # --- tint2 -------------------------------------------------------------
  executor = attrs: ''

    execp = new
    execp_has_icon = 0
    execp_continuous = 0
    execp_markup = 0
    execp_font = @font@ @fontSize@
    execp_font_color = @text@ 100
    execp_padding = 6 0
    execp_background_id = 7
    execp_centered = 1
    ${concatStrings (lib.mapAttrsToList (k: v: "execp_${k} = ${v}\n") attrs)}'';

  tint2Generated = ''

    #-------------------------------------
    # Items, executors and buttons (modules/desktops/openbox.nix)
    panel_items = TE${optionalString ppd "E"}${optionalString laptop "B"}SCP
    ${
      executor {
        command = "${c.volume} get";
        interval = "2";
        tooltip = "Click: mixer. Right-click: mute. Scroll: volume.";
        lclick_command = c.audio;
        rclick_command = c.volumeMute;
        uwheel_command = c.volumeUp;
        dwheel_command = c.volumeDown;
      }
    }${
      optionalString ppd (executor {
        # Run with sh -c by tint2.
        command = "echo \"PROFILE $(${c.powerProfile} get)\"";
        interval = "10";
        tooltip = "Power profile. Click: next profile.";
        lclick_command = "${c.powerProfile} next";
      })
    }
    button = new
    button_text = POWER
    button_font = @font@ @fontSize@
    button_font_color = @text@ 100
    button_padding = 6 0
    button_background_id = 7
    button_centered = 1
    button_tooltip = Lock, log out, suspend, reboot or shut down
    button_lclick_command = ${c.power}
  '';

  tint2Template = builtins.readFile ../../themes/tint2/tint2rc.in + tint2Generated;
  rcTemplate = builtins.readFile ../../themes/openbox/rc.xml.in;

  # tint2's stock panel (its default tint2rc): black panel, gray tasks,
  # light text, orange urgent tasks.
  tint2Native = renderWith {
    theme = "native";
    mode = "dark and light";
    background = "#000000";
    text = "#ffffff";
    focused = "#e3e3e3";
    unfocused = "#aaaaaa";
    separator = "#333333";
    surface = "#2a2a2a";
    muted = "#e3e3e3";
    selection = "#555555";
    selectionText = "#ffffff";
    urgent = "#aa4400";
    urgentText = "#ffffff";
    font = "sans";
    fontSize = "9";
    barHeightPx =
      toString
        (themeLib.sizes {
          fonts.fontSize = 9;
          pixelScale = if display == null then 1 else display.scale;
        }).barHeightPx;
  } tint2Template;

  # Openbox's stock theme and fonts.
  rcNative = renderWith {
    theme = "native";
    gtkTheme = "Clearlooks";
    font = "sans";
    fontSize = "9";
  } rcTemplate;

  tint2Launcher = pkgs.writeShellApplication {
    name = "rot-tint2";
    runtimeInputs = [ pkgs.tint2 ];
    text = ''
      # The user's link (stable across mode switches), else the system tree.
      exec tint2 -c "$(${c.themeFile} tint2rc)"
    '';
  };

  isRunning = ''case "$(${pkgs.xprop}/bin/xprop -root -notype _OB_VERSION)" in *=*) true ;; *) false ;; esac'';
in
{
  config = mkIf (cfg.desktop == "openbox") {
    services.xserver.windowManager.session = [
      {
        name = "openbox";
        start = ''
          rot_openbox_rc="''${XDG_CONFIG_HOME:-$HOME/.config}/openbox/rc.xml"
          if [ -e "$rot_openbox_rc" ]; then
            ${openbox}/bin/openbox --startup "${systemctl} --user start rot-tint2.service" &
          else
            ${openbox}/bin/openbox \
              --config-file "$(${c.themeFile} openbox-rc.xml)" \
              --startup "${systemctl} --user start rot-tint2.service" &
          fi
          waitPID=$!
        '';
      }
    ];

    # Openbox looks its theme up by name in $XDG_DATA_DIRS/themes: the Rot
    # openbox-3 themes come with rot-gtk-theme (modules/appearance),
    # Clearlooks with openbox.
    environment.systemPackages = [ openbox ];

    environment.etc = {
      "xdg/openbox/rot-keyboard.xml".text = keyboard;
      "xdg/openbox/menu.xml".text = menu;
    };

    # Started by Openbox (--startup) once it manages the screen; stopped
    # with the session.
    systemd.user.services.rot-tint2 = {
      description = "Panel for the Rot Openbox session";
      partOf = [ "graphical-session.target" ];
      serviceConfig = {
        ExecStart = "${tint2Launcher}/bin/rot-tint2";
        Restart = "on-failure";
        RestartSec = 2;
      };
    };

    rot.session.x11 = {
      windowManager = "openbox";
      themeFiles = {
        "openbox-rc.xml" = {
          template = rcTemplate;
          native = rcNative;
        };
        "tint2rc" = {
          template = tint2Template;
          native = tint2Native;
        };
      };
      inherit isRunning;
      reload = ''
        ${openbox}/bin/openbox --reconfigure
        if ${systemctl} --user --quiet is-active rot-tint2.service; then
          ${systemctl} --user kill --kill-whom=main --signal=SIGUSR1 rot-tint2.service
        else
          ${systemctl} --user start rot-tint2.service
        fi
      '';
      logout = "${openbox}/bin/openbox --exit";
    };
  };
}
