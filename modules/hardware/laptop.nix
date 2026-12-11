# Laptop power policy (rot.hardware.laptop, set from the machine profile or
# by the installer from battery/lid detection).
#
#   - power-profiles-daemon: balanced by default, user-selectable
#     power-saver/performance through desktop controls or
#     `powerprofilesctl`; D-Bus activated on request. Upstream asserts that
#     it is not combined with TLP or auto-cpufreq; set
#     `services.power-profiles-daemon.enable = false` to use one of those.
#   - UPower: battery state for status bars, desktops and low-battery
#     handling.
#   - iio-sensor-proxy: ambient light and orientation sensors of
#     convertibles and tablets for automatic brightness and screen
#     rotation in full desktops; udev starts it only when a sensor exists.
#   - logind lid handling: suspend on lid close, also on external power,
#     and do nothing while docked (an external display is in use). These are
#     systemd's own defaults, stated explicitly so desktops and users see
#     where they come from.
#
# No CPU frequency governor is forced; the kernel's and platform's choice
# stands (the Asahi module selects schedutil on Apple Silicon).
{
  config,
  lib,
  ...
}:
{
  config = lib.mkIf config.rot.hardware.laptop {
    services.power-profiles-daemon.enable = lib.mkDefault true;
    services.upower.enable = lib.mkDefault true;
    hardware.sensor.iio.enable = lib.mkDefault true;

    services.logind.settings.Login = {
      HandleLidSwitch = lib.mkDefault "suspend";
      HandleLidSwitchExternalPower = lib.mkDefault "suspend";
      HandleLidSwitchDocked = lib.mkDefault "ignore";
    };
  };
}
