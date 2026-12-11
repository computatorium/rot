# Changelog

What changes in each Rot release, written for the people who use Rot.
`rot update` shows the sections between the installed version and the new
one, and the automatic updates put the headline of the new version in their
notification. docs/maintaining.md explains how to write an entry.

<!--
Format (Keep a Changelog, https://keepachangelog.com/en/1.1.0/):

## [MAJOR.MINOR.PATCH] - YYYY-MM-DD

One sentence that sums up the release. It is the notification headline.

### Added / Changed / Fixed / Removed / Security
- One line per change, saying what people notice and what to do, if anything.

New entries go under [Unreleased]; release/bump.sh turns them into the
version's section.
-->

## [Unreleased]

The first release of Rot: calm, minimal NixOS for x86-64 PCs and Apple
Silicon Macs.

### Added
- One command installs Rot: `curl -fsSL <site>/install | sh` puts it beside
  macOS on Apple Silicon Macs, and beside the running system or onto a USB
  stick on x86-64 UEFI PCs; `--uninstall` removes it again from the other
  system. Macs also get a recovery image.
- Rot in a virtual machine: `nix run github:computatorium/rot#vm`, or the
  VM image for virt-manager, GNOME Boxes, UTM and others (docs/vm.md).
- Fourteen desktop profiles, from lean window managers with a complete
  session (Sway, Hyprland, niri, i3, awesome, bspwm, Openbox) to full
  desktops (Plasma, GNOME, Xfce, LXQt, MATE, Cinnamon) and a console-only
  system.
- Application groups you turn on and off with `rot group`, programs from
  Nixpkgs with `rot install`, and programs and third-party repositories
  (PPAs, COPRs, OBS) from other distributions with `rot pkg`.
- The Rot look across GTK, Qt and every desktop: palettes and accents with
  `rot theme set`, light and dark modes that `rot theme toggle` switches at
  once, and fonts with `rot theme fonts` and `rot theme font` (interface,
  monospace, serif and emoji fonts, size and coverage); your font choices
  stay when the mode changes.
- The `rot` command: status, settings, updates, rollback, cleanup and
  `rot doctor`, all on top of ordinary NixOS files in `/etc/nixos`.
- Automatic updates: new releases download and build in the background and
  are used from the next boot; a boot that fails falls back to the previous
  system. `rot set updates off` turns them off.
- AI agents and editors: `rot mcp` serves Rot's commands over the Model
  Context Protocol, and `rot agents setup` connects the agents and editors
  of the `ai-tools` and `editors` groups to it.
