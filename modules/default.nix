# Every Rot module, imported explicitly. Profiles and groups gate themselves
# with `lib.mkIf` on `config.rot.desktop` and `config.rot.groups.<id>.enable`.
# base/settings.nix applies the host flake's rot.json to those options.
{
  imports = [
    ./options.nix

    ./base/settings.nix
    ./base/packages.nix
    ./base/nix.nix
    ./base/core.nix
    ./base/boot.nix
    ./base/management.nix
    ./base/updates.nix
    ./base/compat.nix
    ./base/schema.nix

    ./platforms/pc.nix
    ./platforms/apple-silicon.nix
    ./platforms/vm.nix

    ./hardware/machines.nix
    ./hardware/laptop.nix
    ./hardware/nvidia.nix
    ./hardware/graphics.nix
    ./hardware/input.nix
    ./hardware/fingerprint.nix

    ./appearance/default.nix
    ./appearance/boot.nix

    ./desktops/common/graphical.nix
    ./desktops/common/lean.nix
    ./desktops/common/lean-wayland.nix
    ./desktops/common/lean-x11.nix

    ./desktops/console.nix
    ./desktops/sway.nix
    ./desktops/hyprland.nix
    ./desktops/niri.nix
    ./desktops/i3.nix
    ./desktops/awesome.nix
    ./desktops/bspwm.nix
    ./desktops/openbox.nix
    ./desktops/plasma.nix
    ./desktops/gnome.nix
    ./desktops/xfce.nix
    ./desktops/lxqt.nix
    ./desktops/mate.nix
    ./desktops/cinnamon.nix

    ./groups/web.nix
    ./groups/files.nix
    ./groups/viewers.nix
    ./groups/media.nix
    ./groups/office.nix
    ./groups/desktop-tools.nix
    ./groups/print-scan.nix
    ./groups/development.nix
    ./groups/editors.nix
    ./groups/ai-tools.nix
    ./groups/containers.nix
    ./groups/virtual-machines.nix
    ./groups/gaming.nix
    ./groups/x86-translation.nix
    ./groups/flatpak.nix
    ./groups/appimage.nix
    ./groups/creative.nix
    ./groups/communications.nix
    ./groups/appearance-extras.nix
    ./groups/foreign-packages.nix
  ];
}
