# Application group `communications`: mail and calendars.
#
#   plasma    KDE PIM is native (programs.kde-pim, enabled by default by the
#             Plasma module: Akonadi, KMail, Kontact, Merkuro). Enabled:
#             kept, nothing added. Disabled: programs.kde-pim is turned off,
#             which removes KMail/Kontact/Merkuro and the Akonadi server.
#   others    no native mail client at this revision (GNOME installs
#             Evolution Data Server for calendars but no mail application).
#             Thunderbird is added through programs.thunderbird (policies
#             file, upstream defaults) with `thunderbird.desktop` as the
#             mailto: and saved-message (.eml) handler. Calendar files keep
#             the desktop's own handler.
{
  config,
  lib,
  ...
}:
let
  g = import ./lib.nix { inherit config lib; };
  enabled = g.enabled "communications";
  plasma = g.on "plasma";

  mailDesktop = "thunderbird.desktop";
in
{
  config = lib.mkMerge [
    (lib.mkIf (enabled && !plasma) {
      programs.thunderbird.enable = lib.mkDefault true;

      xdg.mime.defaultApplications = {
        "x-scheme-handler/mailto" = mailDesktop;
        "message/rfc822" = mailDesktop;
      };
    })

    # The Plasma module sets `programs.kde-pim.enable = mkDefault true`. A
    # second mkDefault would conflict with it, and a plain definition would
    # conflict with a user who enables KDE PIM explicitly; priority 900 sits
    # between the two, so the group's removal wins over the desktop default
    # and an explicit user setting still wins over the group.
    (lib.mkIf (!enabled && plasma) {
      programs.kde-pim.enable = lib.mkOverride 900 false;
    })
  ];
}
