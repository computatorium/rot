# First start of a preinstalled Rot image (rot.installer.firstBoot).
#
# The image's generation starts in multi-user.target (kernel parameter of
# this generation only), and rot-firstboot runs `rot-install --firstboot`
# on tty1: user, language, keyboard, time zone and desktop. Exit status 0
# means Rot is configured: the host's own generation is active and its
# graphical session is started. Anything else offers to try again, a root
# shell, or powering off; setup starts again at the next start of this
# generation.
#
# Used by the VM images and the Apple Silicon package.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  firstboot = pkgs.writeShellApplication {
    name = "rot-firstboot";
    runtimeInputs = [
      pkgs.coreutils
      config.systemd.package
    ];
    text = ''
      marker=/var/lib/rot/firstboot-complete

      start_session() {
        systemctl start --no-block graphical.target
      }

      if [ -e "$marker" ]; then
        start_session
        exit 0
      fi

      while true; do
        status=0
        ${lib.getExe config.rot.packages.rot-install} --firstboot || status=$?
        if [ "$status" -eq 0 ]; then
          mkdir -p "$(dirname "$marker")"
          touch "$marker"
          start_session
          exit 0
        fi
        echo
        echo "Rot setup did not finish (status $status)."
        echo
        echo "  Enter  try again"
        echo "  s      open a root shell; setup starts again when it exits"
        echo "  p      power off; setup starts again at the next start"
        echo
        read -r -p "> " choice || choice=p
        case "$choice" in
          s | S) bash -l || true ;;
          p | P)
            systemctl poweroff
            exit 0
            ;;
        esac
      done
    '';
  };
in
{
  config = lib.mkIf config.rot.installer.firstBoot {
    boot.kernelParams = [ "systemd.unit=multi-user.target" ];

    # rot-install's text sizes on the console (setfont ter-v16n ... ter-v32n).
    console.packages = [ pkgs.terminus_font ];

    # Type simple and no Before= dependencies: rot-install activates the new
    # generation while this runs, and switch-to-configuration waits for the
    # jobs it starts, so nothing it starts may wait for this unit. The unit
    # is not part of the new generation and must keep running through the
    # switch (X-StopOnRemoval).
    systemd.services.rot-firstboot = {
      description = "Set up Rot on its first start";
      wantedBy = [ "multi-user.target" ];
      after = [
        "systemd-user-sessions.service"
        "plymouth-quit-wait.service"
      ];
      path = [
        "/run/wrappers"
        "/run/current-system/sw"
      ];
      environment.TERM = "linux";
      restartIfChanged = false;
      unitConfig."X-StopOnRemoval" = false;
      serviceConfig = {
        ExecStart = lib.getExe firstboot;
        StandardInput = "tty";
        StandardOutput = "tty";
        StandardError = "tty";
        TTYPath = "/dev/tty1";
        TTYReset = true;
        TTYVHangup = true;
        TTYVTDisallocate = true;
      };
    };
  };
}
