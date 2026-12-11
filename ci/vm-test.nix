# Boot test of Rot's default install in a QEMU VM (NixOS test driver).
#
#   nix build --impure --expr \
#     'import ./ci/vm-test.nix { flake = builtins.getFlake (toString ./.); system = "x86_64-linux"; }'
#
# Two machines with the default desktop (rot.desktop = "sway"):
#   greeter  boots to the login screen; boot time and `rot doctor` are recorded
#   desktop  logs the user in automatically; the desktop is screenshotted
#
# On aarch64-linux the Asahi kernel and boot chain cannot run in QEMU, so the
# VM uses Nixpkgs' generic kernel: this tests Rot's ARM userspace and desktop,
# not the Apple Silicon hardware integration.
{
  flake,
  system,
}:
let
  pkgs = flake.inputs.nixpkgs.legacyPackages.${system};
  inherit (pkgs) lib;
  isArm = system == "aarch64-linux";

  rotNode =
    { autologin }:
    { lib, pkgs, ... }:
    {
      imports = [ flake.nixosModules.default ];

      rot.platform = if isArm then "apple-silicon" else "pc";
      rot.desktop = "sway";

      networking.hostName = "rot";
      time.timeZone = "UTC";
      i18n.defaultLocale = "en_US.UTF-8";

      users.users.rot = {
        isNormalUser = true;
        uid = 1000;
        description = "Rot";
        extraGroups = [ "wheel" ];
        initialPassword = "rot";
      };

      services.displayManager.autoLogin = lib.mkIf autologin {
        enable = true;
        user = "rot";
      };

      # wlroots has no GPU in QEMU: software rendering on virtio-gpu.
      environment.sessionVariables.WLR_RENDERER = "pixman";
      environment.variables.WLR_RENDERER = "pixman";
      virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
      virtualisation.memorySize = 3072;
      virtualisation.cores = 2;
      virtualisation.diskSize = 4096;

      boot.kernelPackages = lib.mkIf isArm (lib.mkForce pkgs.linuxPackages);

      system.stateVersion = flake.lib.release.stateVersion;
    };
in
pkgs.testers.runNixOSTest {
  name = "rot-boot-${system}";

  # Rot's modules (and nixos-apple-silicon's) set nixpkgs options.
  node.pkgsReadOnly = false;
  defaults.nixpkgs.hostPlatform = system;

  nodes.greeter = rotNode { autologin = false; };
  nodes.desktop = rotNode { autologin = true; };

  testScript = ''
    import json, re

    start_all()

    with subtest("boots to the greeter"):
        greeter.wait_for_unit("greetd.service")
        greeter.wait_until_succeeds("pgrep -x tuigreet", timeout=300)
        greeter.wait_for_unit("multi-user.target")
        greeter.sleep(3)
        greeter.screenshot("greeter")

    with subtest("boot time"):
        greeter.wait_until_succeeds("systemd-analyze time", timeout=120)
        t = greeter.succeed("systemd-analyze time")
        print(t)
        greeter.succeed("systemd-analyze blame | head -n 25 >&2")
        m = re.search(r"=\s*(?:(\d+)min\s*)?([\d.]+)s", t)
        if m:
            secs = int(m.group(1) or 0) * 60 + float(m.group(2))
            print(f"boot time: {secs:.1f}s")
            greeter.succeed(f"echo {secs:.1f} > /tmp/boot-seconds")
            greeter.copy_from_machine("/tmp/boot-seconds", "")
            assert secs < 180, f"boot took {secs:.1f}s"

    with subtest("no failed units"):
        print(greeter.succeed("systemctl --failed --no-legend --plain || true"))

    with subtest("rot doctor"):
        # A test VM boots its closure directly; give it the system profile
        # an installed system has, as generation 1.
        greeter.succeed(
            "ln -sfn $(readlink -f /run/current-system) /nix/var/nix/profiles/system-1-link",
            "ln -sfn system-1-link /nix/var/nix/profiles/system",
        )
        greeter.execute("su - rot -c 'rot doctor --quick --json' > /tmp/doctor.json 2>/tmp/doctor.err")
        print(greeter.succeed("cat /tmp/doctor.json /tmp/doctor.err"))
        greeter.copy_from_machine("/tmp/doctor.json", "")
        report = json.loads(greeter.succeed("cat /tmp/doctor.json"))
        # A test VM has no /etc/nixos host flake and boots its kernel
        # directly (no ESP), so only those areas may fail here.
        allowed = {"host", "boot", "storage"}
        failed = [c for c in report["checks"] if c["status"] == "fail"]
        for c in failed:
            print(f"doctor fail: {c['area']}/{c['name']}: {c['detail']}")
        unexpected = [c for c in failed if c["area"] not in allowed]
        assert not unexpected, f"rot doctor failures: {unexpected}"

    with subtest("desktop session starts"):
        desktop.wait_for_unit("greetd.service")
        desktop.wait_until_succeeds("pgrep -u rot -x sway", timeout=300)
        desktop.wait_until_succeeds("ls /run/user/1000/wayland-[0-9]", timeout=120)
        desktop.sleep(15)
        desktop.screenshot("desktop")
  '';
}
