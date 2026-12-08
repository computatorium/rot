# Ordinary NixOS settings of a freshly installed Rot on an Apple Silicon Mac.
#
# This is the configuration the Rot package for the Asahi installer starts
# with. On the first start, `rot-install --firstboot` asks for the user, the
# language, the keyboard, the time zone and the desktop, and rewrites this
# file with those choices. From then on it belongs to you: edit it freely
# (`rot edit`), then `rot apply`.
{ ... }:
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

  # Seconds the boot menu waits; null always shows it.
  boot.loader.timeout = 2;

  # The NixOS release this installation was first created with. Do not
  # change it when updating Rot.
  system.stateVersion = "26.11";
}
