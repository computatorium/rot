# shellcheck shell=sh
# The last part of the bootstrap: only definitions come before this, so a
# download cut short does nothing.

rot_usage() {
  cat <<EOF
Install Rot $ROT_VERSION on this computer:

  curl -fsSL $ROT_SITE/install | sh

On a Mac with Apple silicon, Rot goes beside macOS. On a Linux PC, Rot goes
beside what is installed when there is room, otherwise onto a USB stick.
Nothing changes before you confirm.

Options (curl -fsSL $ROT_SITE/install | sh -s -- OPTION):
  --uninstall remove Rot: run it in macOS, or on a PC in the other system
              or a live USB; it shows what goes and asks first
  --usb       PC: write a USB installer instead of installing beside
  --maintain  Mac: the Asahi Linux installer's repair, firmware and m1n1
              options for an installed Rot
  --dry-run   show the plan and stop
  --help      this text

ROT_DOWNLOAD_DIR sets where downloads are kept until they are used.
EOF
}

rot_main() {
  ui_init
  for arg in "$@"; do
    case $arg in
      --usb) ROT_FORCE_USB=1 ;;
      --maintain) ROT_MAINTAIN=1 ;;
      --uninstall) ROT_UNINSTALL=1 ;;
      --dry-run) ROT_DRY_RUN=1 ;;
      -h | --help)
        rot_usage
        exit 0
        ;;
      *) die "Unknown option: $arg (see --help)." ;;
    esac
  done
  rot_traps
  case $(uname -s) in
    Darwin) mac_main ;;
    Linux) linux_main ;;
    *) die "Run this on macOS (Apple silicon) or on Linux (x86-64 PC). On Windows, write the PC image ($ROT_PC_ISO) to a USB stick with a raw image writer and start the PC from it." ;;
  esac
}

rot_main "$@"
