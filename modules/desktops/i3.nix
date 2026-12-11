# i3: tiling X11 window manager with i3bar and i3status-rust.
#
# The shared lean X11 session (common/lean-x11.nix) provides LightDM, the
# terminal, launcher, notifications, locking, screenshots, portals and the
# theme mechanism. This module adds the generated /etc/i3/config (passed with
# -c), the bar's status program and i3's theme files:
#
#   ~/.local/state/rot/theme/i3.conf             font, window colours, bar
#   ~/.local/state/rot/theme/i3status-rust.toml  status bar colours
#
# `rot theme` retargets the link and runs `i3-msg reload`; the bar's
# status_command names the mode (rot-i3status ignores the argument), so
# i3bar restarts i3status-rust with the new colours. The key bindings match
# the Sway profile. Personal additions go in ~/.config/i3/config.d/*.conf.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    concatMapStrings
    mkIf
    optionalString
    ;

  cfg = config.rot;
  c = cfg.session.x11.commands;
  i3 = config.services.xserver.windowManager.i3.package;
  i3msg = "${i3}/bin/i3-msg";

  session = import ./common/session-lib.nix { inherit config lib pkgs; };

  # The same i3status-rust blocks as Sway's bar; the theme file comes from
  # the active mode (themes/i3status-rust, shared with Sway).
  status = session.mkI3status (
    session.statusBlocks {
      inherit (c) network audio power;
      networkAlt = "${c.terminal} -e ${pkgs.networkmanager}/bin/nmtui";
    }
  );

  # --- /etc/i3/config ----------------------------------------------------
  exec = key: cmd: "bindsym ${key} exec --no-startup-id ${cmd}\n";

  workspaces = concatMapStrings (
    n:
    let
      key = if n == 10 then "0" else toString n;
    in
    ''
      bindsym $mod+${key} workspace number ${toString n}
      bindsym $mod+Shift+${key} move container to workspace number ${toString n}
    ''
  ) (lib.range 1 10);

  directions =
    concatMapStrings
      (d: ''
        bindsym $mod+${d.vi} focus ${d.dir}
        bindsym $mod+${d.arrow} focus ${d.dir}
        bindsym $mod+Shift+${d.vi} move ${d.dir}
        bindsym $mod+Shift+${d.arrow} move ${d.dir}
      '')
      [
        {
          vi = "h";
          arrow = "Left";
          dir = "left";
        }
        {
          vi = "j";
          arrow = "Down";
          dir = "down";
        }
        {
          vi = "k";
          arrow = "Up";
          dir = "up";
        }
        {
          vi = "l";
          arrow = "Right";
          dir = "right";
        }
      ];

  i3Config = ''
    # Rot i3 session (modules/desktops/i3.nix).
    #
    # Font, window colours and the bar come from the active Rot theme,
    # ~/.local/state/rot/theme/i3.conf, and follow `rot theme`. Personal
    # additions: ~/.config/i3/config.d/*.conf (read last). This file is
    # passed with -c, so ~/.config/i3/config is not read.

    set $mod Mod4
    set $rot_status ${status}/bin/rot-i3status

    include ~/.local/state/rot/theme/i3.conf

    floating_modifier $mod
    tiling_drag modifier titlebar
    default_border pixel 1
    default_floating_border pixel 1
    hide_edge_borders smart
    gaps inner 4
    smart_gaps on
    focus_on_window_activation smart

    for_window [window_role="pop-up"] floating enable
    for_window [window_type="dialog"] floating enable
    for_window [class="Arandr"] floating enable
    for_window [class="Pavucontrol"] floating enable
    for_window [class="Nm-connection-editor"] floating enable
    for_window [class="Blueman-manager"] floating enable

    # Applications
    ${exec "$mod+Return" c.terminal}${exec "$mod+d" c.launcher}${
      optionalString (c.browser != null) (exec "$mod+b" c.browser)
    }${optionalString (c.files != null) (exec "$mod+n" c.files)}${exec "$mod+p" c.displays}
    # Session
    ${exec "$mod+Mod1+l" c.lock}${exec "$mod+Shift+e" c.power}bindsym $mod+Shift+c reload
    bindsym $mod+Shift+r restart

    # Screenshots (selection bindings act on release so that slop can grab
    # the pointer and keyboard)
    ${exec "Print" c.screenshotFull}${exec "--release Shift+Print" c.screenshotArea}${exec "--release $mod+Shift+s" c.screenshotArea}${exec "--release Control+Print" c.screenshotWindow}
    # Media, brightness and display keys
    ${exec "XF86AudioRaiseVolume" c.volumeUp}${exec "XF86AudioLowerVolume" c.volumeDown}${exec "XF86AudioMute" c.volumeMute}${exec "XF86AudioMicMute" c.micMute}${exec "XF86MonBrightnessUp" c.brightnessUp}${exec "XF86MonBrightnessDown" c.brightnessDown}${exec "XF86AudioPlay" c.mediaPlay}${exec "XF86AudioPause" c.mediaPlay}${exec "XF86AudioNext" c.mediaNext}${exec "XF86AudioPrev" c.mediaPrevious}${exec "XF86Display" c.displays}
    # Windows
    bindsym $mod+Shift+q kill
    ${directions}
    # $mod+b is the browser when the web group is enabled, so horizontal
    # splitting is on $mod+Shift+b in every installation (as in Sway).
    bindsym $mod+Shift+b split h
    bindsym $mod+v split v
    bindsym $mod+f fullscreen toggle
    bindsym $mod+s layout stacking
    bindsym $mod+w layout tabbed
    bindsym $mod+e layout toggle split
    bindsym $mod+Shift+space floating toggle
    bindsym $mod+space focus mode_toggle
    bindsym $mod+a focus parent
    bindsym $mod+Shift+minus move scratchpad
    bindsym $mod+minus scratchpad show

    # Workspaces
    ${workspaces}
    mode "resize" {
        bindsym h resize shrink width 10 px or 10 ppt
        bindsym j resize grow height 10 px or 10 ppt
        bindsym k resize shrink height 10 px or 10 ppt
        bindsym l resize grow width 10 px or 10 ppt
        bindsym Left resize shrink width 10 px or 10 ppt
        bindsym Down resize grow height 10 px or 10 ppt
        bindsym Up resize shrink height 10 px or 10 ppt
        bindsym Right resize grow width 10 px or 10 ppt
        bindsym Return mode "default"
        bindsym Escape mode "default"
        bindsym $mod+r mode "default"
    }
    bindsym $mod+r mode "resize"

    include ~/.config/i3/config.d/*.conf
  '';
in
{
  config = mkIf (cfg.desktop == "i3") {
    services.xserver.windowManager.i3 = {
      enable = true;
      configFile = lib.mkDefault (pkgs.writeText "rot-i3-config" i3Config);
      # The module's default adds dmenu and i3status; rofi and
      # i3status-rust replace them.
      extraPackages = [ ];
    };

    rot.session.x11 = {
      windowManager = "i3";
      themeFiles = {
        "i3.conf" = {
          template = builtins.readFile ../../themes/i3/i3.conf.in;
          native = builtins.readFile ../../themes/i3/native.conf;
        };
        "i3status-rust.toml" = {
          template = builtins.readFile ../../themes/i3status-rust/i3status-rust.toml.in;
          native = builtins.readFile ../../themes/i3status-rust/native.toml;
        };
      };
      isRunning = "${i3msg} -t get_version";
      reload = "${i3msg} -q reload";
      logout = "${i3msg} -q exit";
    };
  };
}
