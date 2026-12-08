# Ordinary NixOS settings for this machine. This file belongs to you: edit
# it freely (`rot edit` opens it), then `rot apply` or
# `sudo nixos-rebuild boot --flake /etc/nixos#rot`.
#
# Rot's own choices (desktop, application groups, appearance, hardware
# options) live in ./rot.json, changed with `rot set` and `rot group`;
# other Rot options in ./rot.nix; hardware detection and file systems in
# ./hardware-configuration.nix. `rot option <name>` explains any option.
{
  config,
  lib,
  pkgs,
  ...
}:
{
  networking.hostName = "rot";

  time.timeZone = "UTC";
  i18n.defaultLocale = "en_US.UTF-8";

  # Keyboard layout on the text console and in graphical sessions.
  console.keyMap = "us";
  services.xserver.xkb = {
    layout = "us";
    variant = "";
  };

  # The administrator. `wheel` grants sudo, `networkmanager` lets the user
  # manage connections. Set the password with `sudo passwd rot`; no password
  # or secret ever belongs in this file.
  users.users.rot = {
    isNormalUser = true;
    description = "Rot";
    extraGroups = [
      "wheel"
      "networkmanager"
    ];
  };

  # Optional automatic login into the graphical session:
  # services.displayManager.autoLogin = {
  #   enable = true;
  #   user = "rot";
  # };

  # Seconds the boot menu waits; null always shows it.
  boot.loader.timeout = 2;

  # Packages for every user, beyond Rot's groups:
  # environment.systemPackages = [ pkgs.ripgrep ];

  # The NixOS release this installation was first created with. It keeps
  # stateful defaults (database formats, state directories) stable across
  # updates. Do not change it when updating Rot.
  system.stateVersion = "26.11";
}
