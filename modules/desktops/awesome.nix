# awesome: programmable X11 window manager with its own wibar.
#
# The shared lean X11 session (common/lean-x11.nix) provides LightDM, the
# terminal, launcher, notifications (dunst; naughty is never loaded),
# locking, screenshots, portals and the theme mechanism. This module adds a
# complete /etc/xdg/awesome/rc.lua (a personal ~/.config/awesome/rc.lua
# replaces it) and the theme file
#
#   ~/.local/state/rot/theme/awesome-theme.lua   beautiful theme
#
# `rot theme` retargets the link and restarts awesome in place through
# awesome-client (clients, tags and layouts are kept).
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkIf;

  cfg = config.rot;
  c = cfg.session.x11.commands;
  laptop = cfg.hardware.laptop;
  awesome = config.services.xserver.windowManager.awesome.package;

  # awesome-client talks to awesome over the session bus with dbus-send.
  awesomeClient = "PATH=${pkgs.dbus}/bin:$PATH ${awesome}/bin/awesome-client";

  # Battery text for the wibar: "BAT 87%", "BAT 87% +" while charging,
  # nothing without a battery.
  battery = pkgs.writeShellApplication {
    name = "rot-awesome-battery";
    runtimeInputs = [ pkgs.coreutils ];
    text = ''
      for dir in /sys/class/power_supply/*; do
        [ "$(cat "$dir/type" 2>/dev/null || true)" = Battery ] || continue
        [ "$(cat "$dir/scope" 2>/dev/null || echo System)" = System ] || continue
        capacity=$(cat "$dir/capacity" 2>/dev/null) || continue
        status=$(cat "$dir/status" 2>/dev/null || true)
        case "$status" in
          Charging) echo "BAT $capacity% +" ;;
          Full) echo "BAT full" ;;
          *) echo "BAT $capacity%" ;;
        esac
        exit 0
      done
    '';
  };

  lua = builtins.toJSON;
  optionalCommand = v: if v == null then "nil" else lua v;

  rcLua = ''
    -- Rot awesome session (modules/desktops/awesome.nix).
    --
    -- Colours, font, gaps and borders come from the active Rot theme,
    -- ~/.local/state/rot/theme/awesome-theme.lua, and follow `rot theme`.
    -- A personal ~/.config/awesome/rc.lua replaces this file.

    local gears = require("gears")
    local awful = require("awful")
    require("awful.autofocus")
    local wibox = require("wibox")
    local beautiful = require("beautiful")

    local cmd = {
      terminal = ${lua c.terminal},
      launcher = ${lua c.launcher},
      power = ${lua c.power},
      lock = ${lua c.lock},
      screenshot_full = ${lua c.screenshotFull},
      screenshot_area = ${lua c.screenshotArea},
      screenshot_window = ${lua c.screenshotWindow},
      volume = ${lua c.volume},
      brightness_up = ${lua c.brightnessUp},
      brightness_down = ${lua c.brightnessDown},
      media_play = ${lua c.mediaPlay},
      media_next = ${lua c.mediaNext},
      media_previous = ${lua c.mediaPrevious},
      power_profile = ${lua c.powerProfile},
      displays = ${lua c.displays},
      audio = ${lua c.audio},
      browser = ${optionalCommand c.browser},
      files = ${optionalCommand c.files},
      battery = ${lua "${battery}/bin/rot-awesome-battery"},
      notify = ${lua "${pkgs.libnotify}/bin/notify-send"},
    }
    local laptop = ${lib.boolToString laptop}
    local power_profiles = ${lib.boolToString config.services.power-profiles-daemon.enable}
    local modkey = "Mod4"

    -- {{{ Errors: reported through the notification daemon (dunst)
    local function notify_error(title, text)
      awful.spawn({ cmd.notify, "--urgency=critical", "--app-name=awesome", title, text })
    end

    if awesome.startup_errors then
      notify_error("awesome: errors during startup", awesome.startup_errors)
    end

    do
      local in_error = false
      awesome.connect_signal("debug::error", function(err)
        if in_error then
          return
        end
        in_error = true
        notify_error("awesome: error", tostring(err))
        in_error = false
      end)
    end
    -- }}}

    -- {{{ Theme
    local function theme_file(name)
      local user = os.getenv("HOME") .. "/.local/state/rot/theme/" .. name
      if gears.filesystem.file_readable(user) then
        return user
      end
      return "/etc/rot/theme/${cfg.appearance.mode}/" .. name
    end

    if not beautiful.init(theme_file("awesome-theme.lua")) then
      beautiful.init(gears.filesystem.get_themes_dir() .. "default/theme.lua")
    end
    -- }}}

    awful.layout.layouts = {
      awful.layout.suit.tile,
      awful.layout.suit.tile.bottom,
      awful.layout.suit.max,
      awful.layout.suit.floating,
    }

    -- {{{ Wibar widgets
    local function trim(s)
      return (s:gsub("%s+$", ""))
    end

    local function spawn_and_refresh(command, timer)
      awful.spawn.easy_async(command, function()
        timer:emit_signal("timeout")
      end)
    end

    local clock = wibox.widget.textclock(" %a %d %b  %H:%M ")

    local volume, volume_timer = awful.widget.watch({ cmd.volume, "get" }, 5, function(widget, stdout)
      widget:set_text(" " .. trim(stdout) .. " ")
    end)
    volume:buttons(gears.table.join(
      awful.button({}, 1, function()
        awful.spawn(cmd.audio)
      end),
      awful.button({}, 3, function()
        spawn_and_refresh({ cmd.volume, "mute" }, volume_timer)
      end),
      awful.button({}, 4, function()
        spawn_and_refresh({ cmd.volume, "up" }, volume_timer)
      end),
      awful.button({}, 5, function()
        spawn_and_refresh({ cmd.volume, "down" }, volume_timer)
      end)
    ))

    local function volume_key(action)
      return function()
        spawn_and_refresh({ cmd.volume, action }, volume_timer)
      end
    end

    local status_widgets = { volume }

    if laptop then
      local battery = awful.widget.watch({ cmd.battery }, 30, function(widget, stdout)
        local text = trim(stdout)
        widget:set_text(text == "" and "" or " " .. text .. " ")
      end)
      table.insert(status_widgets, battery)
    end

    if power_profiles then
      local profile, profile_timer = awful.widget.watch({ cmd.power_profile, "get" }, 60, function(widget, stdout)
        widget:set_text(" PROFILE " .. trim(stdout) .. " ")
      end)
      profile:buttons(gears.table.join(awful.button({}, 1, function()
        spawn_and_refresh({ cmd.power_profile, "next" }, profile_timer)
      end)))
      table.insert(status_widgets, profile)
    end

    local power_button = wibox.widget.textbox(" POWER ")
    power_button:buttons(gears.table.join(awful.button({}, 1, function()
      awful.spawn(cmd.power)
    end)))

    local taglist_buttons = gears.table.join(
      awful.button({}, 1, function(t)
        t:view_only()
      end),
      awful.button({ modkey }, 1, function(t)
        if client.focus then
          client.focus:move_to_tag(t)
        end
      end),
      awful.button({}, 3, awful.tag.viewtoggle),
      awful.button({}, 4, function(t)
        awful.tag.viewnext(t.screen)
      end),
      awful.button({}, 5, function(t)
        awful.tag.viewprev(t.screen)
      end)
    )

    local tasklist_buttons = gears.table.join(
      awful.button({}, 1, function(c)
        if c == client.focus then
          c.minimized = true
        else
          c:emit_signal("request::activate", "tasklist", { raise = true })
        end
      end),
      awful.button({}, 4, function()
        awful.client.focus.byidx(1)
      end),
      awful.button({}, 5, function()
        awful.client.focus.byidx(-1)
      end)
    )
    -- }}}

    -- {{{ Screens: solid background, tags, wibar
    local function set_wallpaper(s)
      if beautiful.wallpaper then
        local wallpaper = beautiful.wallpaper
        if type(wallpaper) == "function" then
          wallpaper = wallpaper(s)
        end
        gears.wallpaper.maximized(wallpaper, s, true)
      else
        gears.wallpaper.set(beautiful.wallpaper_color or beautiful.bg_normal)
      end
    end

    screen.connect_signal("property::geometry", set_wallpaper)

    awful.screen.connect_for_each_screen(function(s)
      set_wallpaper(s)

      awful.tag({ "1", "2", "3", "4", "5", "6", "7", "8", "9" }, s, awful.layout.layouts[1])

      s.mytaglist = awful.widget.taglist({
        screen = s,
        filter = awful.widget.taglist.filter.all,
        buttons = taglist_buttons,
      })

      s.mytasklist = awful.widget.tasklist({
        screen = s,
        filter = awful.widget.tasklist.filter.currenttags,
        buttons = tasklist_buttons,
      })

      local right = { layout = wibox.layout.fixed.horizontal }
      for _, widget in ipairs(status_widgets) do
        table.insert(right, widget)
      end
      table.insert(right, wibox.widget.systray())
      table.insert(right, clock)
      table.insert(right, power_button)

      s.mywibox = awful.wibar({ position = "top", screen = s, height = beautiful.wibar_height })
      s.mywibox:setup({
        layout = wibox.layout.align.horizontal,
        { layout = wibox.layout.fixed.horizontal, s.mytaglist },
        s.mytasklist,
        right,
      })
    end)

    root.buttons(gears.table.join(awful.button({}, 4, awful.tag.viewnext), awful.button({}, 5, awful.tag.viewprev)))
    -- }}}

    -- {{{ Key bindings (the same set as the i3 and Sway profiles)
    local function run(command)
      return function()
        awful.spawn(command)
      end
    end

    local globalkeys = gears.table.join(
      -- Applications
      awful.key({ modkey }, "Return", run(cmd.terminal), { description = "terminal", group = "launcher" }),
      awful.key({ modkey }, "d", run(cmd.launcher), { description = "applications", group = "launcher" }),
      awful.key({ modkey }, "p", run(cmd.displays), { description = "displays", group = "launcher" }),

      -- Session
      awful.key({ modkey, "Mod1" }, "l", run(cmd.lock), { description = "lock the screen", group = "session" }),
      awful.key({ modkey, "Shift" }, "e", run(cmd.power), { description = "power menu", group = "session" }),
      awful.key({ modkey, "Shift" }, "c", awesome.restart, { description = "reload awesome", group = "session" }),
      awful.key({ modkey, "Shift" }, "r", awesome.restart, { description = "restart awesome", group = "session" }),

      -- Screenshots (selections act on release so that slop can grab)
      awful.key({}, "Print", run(cmd.screenshot_full), { description = "screenshot", group = "screenshot" }),
      awful.key({ "Shift" }, "Print", nil, run(cmd.screenshot_area), { description = "screenshot of an area", group = "screenshot" }),
      awful.key({ modkey, "Shift" }, "s", nil, run(cmd.screenshot_area), { description = "screenshot of an area", group = "screenshot" }),
      awful.key({ "Control" }, "Print", nil, run(cmd.screenshot_window), { description = "screenshot of the window", group = "screenshot" }),

      -- Media, brightness and display keys
      awful.key({}, "XF86AudioRaiseVolume", volume_key("up")),
      awful.key({}, "XF86AudioLowerVolume", volume_key("down")),
      awful.key({}, "XF86AudioMute", volume_key("mute")),
      awful.key({}, "XF86AudioMicMute", volume_key("mic-mute")),
      awful.key({}, "XF86MonBrightnessUp", run(cmd.brightness_up)),
      awful.key({}, "XF86MonBrightnessDown", run(cmd.brightness_down)),
      awful.key({}, "XF86AudioPlay", run(cmd.media_play)),
      awful.key({}, "XF86AudioPause", run(cmd.media_play)),
      awful.key({}, "XF86AudioNext", run(cmd.media_next)),
      awful.key({}, "XF86AudioPrev", run(cmd.media_previous)),
      awful.key({}, "XF86Display", run(cmd.displays)),

      -- Focus and layout
      awful.key({ modkey }, "h", function() awful.client.focus.bydirection("left") end),
      awful.key({ modkey }, "j", function() awful.client.focus.bydirection("down") end),
      awful.key({ modkey }, "k", function() awful.client.focus.bydirection("up") end),
      awful.key({ modkey }, "l", function() awful.client.focus.bydirection("right") end),
      awful.key({ modkey }, "Left", function() awful.client.focus.bydirection("left") end),
      awful.key({ modkey }, "Down", function() awful.client.focus.bydirection("down") end),
      awful.key({ modkey }, "Up", function() awful.client.focus.bydirection("up") end),
      awful.key({ modkey }, "Right", function() awful.client.focus.bydirection("right") end),
      awful.key({ modkey, "Shift" }, "h", function() awful.client.swap.bydirection("left") end),
      awful.key({ modkey, "Shift" }, "j", function() awful.client.swap.bydirection("down") end),
      awful.key({ modkey, "Shift" }, "k", function() awful.client.swap.bydirection("up") end),
      awful.key({ modkey, "Shift" }, "l", function() awful.client.swap.bydirection("right") end),
      awful.key({ modkey, "Shift" }, "Left", function() awful.client.swap.bydirection("left") end),
      awful.key({ modkey, "Shift" }, "Down", function() awful.client.swap.bydirection("down") end),
      awful.key({ modkey, "Shift" }, "Up", function() awful.client.swap.bydirection("up") end),
      awful.key({ modkey, "Shift" }, "Right", function() awful.client.swap.bydirection("right") end),
      awful.key({ modkey }, "space", function() awful.layout.inc(1) end, { description = "next layout", group = "layout" }),
      awful.key({ modkey, "Control" }, "Left", function() awful.tag.incmwfact(-0.05) end),
      awful.key({ modkey, "Control" }, "Right", function() awful.tag.incmwfact(0.05) end),
      awful.key({ modkey, "Control" }, "Up", function() awful.client.incwfact(0.05) end),
      awful.key({ modkey, "Control" }, "Down", function() awful.client.incwfact(-0.05) end),
      -- Minimized windows play the part of Sway's scratchpad ($mod+minus).
      awful.key({ modkey }, "minus", function()
        local c = awful.client.restore()
        if c then
          c:emit_signal("request::activate", "key.unminimize", { raise = true })
        end
      end, { description = "restore minimized", group = "client" })
    )

    if cmd.browser then
      globalkeys = gears.table.join(globalkeys,
        awful.key({ modkey }, "b", run(cmd.browser), { description = "web browser", group = "launcher" }))
    end
    if cmd.files then
      globalkeys = gears.table.join(globalkeys,
        awful.key({ modkey }, "n", run(cmd.files), { description = "files", group = "launcher" }))
    end

    for i = 1, 9 do
      globalkeys = gears.table.join(globalkeys,
        awful.key({ modkey }, "#" .. i + 9, function()
          local tag = awful.screen.focused().tags[i]
          if tag then
            tag:view_only()
          end
        end),
        awful.key({ modkey, "Shift" }, "#" .. i + 9, function()
          if client.focus then
            local tag = client.focus.screen.tags[i]
            if tag then
              client.focus:move_to_tag(tag)
            end
          end
        end))
    end

    local clientkeys = gears.table.join(
      awful.key({ modkey, "Shift" }, "q", function(c) c:kill() end, { description = "close", group = "client" }),
      awful.key({ modkey }, "f", function(c)
        c.fullscreen = not c.fullscreen
        c:raise()
      end, { description = "fullscreen", group = "client" }),
      awful.key({ modkey, "Shift" }, "space", awful.client.floating.toggle, { description = "floating", group = "client" }),
      awful.key({ modkey }, "m", function(c)
        c.maximized = not c.maximized
        c:raise()
      end, { description = "maximize", group = "client" }),
      awful.key({ modkey, "Shift" }, "minus", function(c) c.minimized = true end, { description = "minimize", group = "client" })
    )

    local clientbuttons = gears.table.join(
      awful.button({}, 1, function(c)
        c:emit_signal("request::activate", "mouse_click", { raise = true })
      end),
      awful.button({ modkey }, 1, function(c)
        c:emit_signal("request::activate", "mouse_click", { raise = true })
        awful.mouse.client.move(c)
      end),
      awful.button({ modkey }, 3, function(c)
        c:emit_signal("request::activate", "mouse_click", { raise = true })
        awful.mouse.client.resize(c)
      end)
    )

    root.keys(globalkeys)
    -- }}}

    -- {{{ Rules
    awful.rules.rules = {
      {
        rule = {},
        properties = {
          border_width = beautiful.border_width,
          border_color = beautiful.border_normal,
          focus = awful.client.focus.filter,
          raise = true,
          keys = clientkeys,
          buttons = clientbuttons,
          screen = awful.screen.preferred,
          placement = awful.placement.no_overlap + awful.placement.no_offscreen,
          titlebars_enabled = false,
        },
      },
      {
        rule_any = {
          type = { "dialog" },
          role = { "pop-up" },
          class = { "Arandr", "Pavucontrol", "Nm-connection-editor", "Blueman-manager" },
        },
        properties = { floating = true, placement = awful.placement.centered },
      },
    }
    -- }}}

    -- {{{ Signals
    client.connect_signal("manage", function(c)
      if awesome.startup and not c.size_hints.user_position and not c.size_hints.program_position then
        awful.placement.no_offscreen(c)
      end
    end)

    client.connect_signal("mouse::enter", function(c)
      c:emit_signal("request::activate", "mouse_enter", { raise = false })
    end)

    client.connect_signal("focus", function(c)
      c.border_color = beautiful.border_focus
    end)
    client.connect_signal("unfocus", function(c)
      c.border_color = beautiful.border_normal
    end)
    -- }}}
  '';
in
{
  config = mkIf (cfg.desktop == "awesome") {
    services.xserver.windowManager.awesome.enable = true;

    environment.etc."xdg/awesome/rc.lua".text = rcLua;

    rot.session.x11 = {
      windowManager = "awesome";
      themeFiles."awesome-theme.lua" = {
        template = builtins.readFile ../../themes/awesome/theme.lua.in;
        native = builtins.readFile ../../themes/awesome/native.lua;
      };
      isRunning = "${awesomeClient} 'return 1'";
      # Restart on the next main-loop iteration, after the D-Bus reply.
      reload = "${awesomeClient} 'require(\"gears\").timer.delayed_call(awesome.restart)'";
      logout = "${awesomeClient} 'awesome.quit()'";
    };
  };
}
