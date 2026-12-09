#!/bin/sh
# Disposable Arch Linux VM for runtime tests. Everything lives in
# target/vm; nothing on the host is modified and nothing runs as root.
#
#   ci/vm.sh up            download (checksum-verified) and boot the VM
#   ci/vm.sh ssh [CMD...]  run a command in the guest (as `arch`, sudo allowed)
#   ci/vm.sh install       build packages from HEAD and install them in the guest
#   ci/vm.sh disk SIZE     attach a blank virtio disk (for installer tests)
#   ci/vm.sh shot FILE     save the guest display as PNG (one-off check)
#   ci/vm.sh down          power off
#   ci/vm.sh reset         power off and discard the guest's changes
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
vm="$root/target/vm"
port=${ROT_VM_PORT:-2222}
seed_port=${ROT_VM_SEED_PORT:-8642}
image=https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2

ssh_vm() {
  ssh -q -i "$vm/id" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
    -o ConnectTimeout=5 -p "$port" arch@127.0.0.1 "$@"
}

running() { [ -f "$vm/qemu.pid" ] && kill -0 "$(cat "$vm/qemu.pid")" 2>/dev/null; }

up() {
  mkdir -p "$vm/seed"
  if [ ! -f "$vm/base.qcow2" ]; then
    curl -fsSL -o "$vm/base.sha256" "$image.SHA256"
    curl -fsSL -o "$vm/base.qcow2.part" "$image"
    (cd "$vm" && sed 's/  .*/  base.qcow2.part/' base.sha256 | sha256sum -c --quiet)
    mv "$vm/base.qcow2.part" "$vm/base.qcow2"
  fi
  [ -f "$vm/id" ] || ssh-keygen -q -t ed25519 -N '' -f "$vm/id"
  [ -f "$vm/disk.qcow2" ] || qemu-img create -q -f qcow2 -b base.qcow2 -F qcow2 "$vm/disk.qcow2" 30G
  cat > "$vm/seed/user-data" <<EOF
#cloud-config
users:
  - name: arch
    sudo: ALL=(ALL) NOPASSWD:ALL
    ssh_authorized_keys:
      - $(cat "$vm/id.pub")
EOF
  printf 'instance-id: rot-vm\nlocal-hostname: rotvm\n' > "$vm/seed/meta-data"
  : > "$vm/seed/vendor-data"
  running && { echo "already running"; return; }
  (cd "$vm/seed" && python3 -m http.server "$seed_port" --bind 127.0.0.1 >/dev/null 2>&1 &
   echo $! > "$vm/seed.pid")
  extra=""
  [ -f "$vm/extra.qcow2" ] && extra="-drive file=$vm/extra.qcow2,if=virtio,serial=rotextra"
  # shellcheck disable=SC2086
  qemu-system-x86_64 -enable-kvm -cpu host -smp 4 -m 4096 \
    -drive "file=$vm/disk.qcow2,if=virtio" $extra \
    -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$port-:22" \
    -smbios "type=1,serial=ds=nocloud;s=http://10.0.2.2:$seed_port/" \
    -device virtio-vga -display none -monitor "unix:$vm/monitor.sock,server,nowait" \
    -serial "file:$vm/serial.log" -daemonize -pidfile "$vm/qemu.pid"
  i=0
  until ssh_vm true 2>/dev/null; do
    i=$((i + 1)); [ $i -lt 60 ] || { echo "VM did not come up; see $vm/serial.log" >&2; exit 1; }
    sleep 3
  done
  echo "VM up (ssh port $port)"
}

down() {
  if running; then ssh_vm sudo systemctl poweroff 2>/dev/null || true; sleep 3
    running && kill "$(cat "$vm/qemu.pid")"; fi
  [ -f "$vm/seed.pid" ] && kill "$(cat "$vm/seed.pid")" 2>/dev/null || true
  rm -f "$vm/qemu.pid" "$vm/seed.pid"
}

case "${1:-}" in
  up) up ;;
  ssh) shift; ssh_vm "$@" ;;
  install)
    "$root/ci/build-packages.sh" >/dev/null
    scp -q -i "$vm/id" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -P "$port" \
      "$root"/target/pkg/*/*.pkg.tar.zst arch@127.0.0.1:/tmp/
    # shellcheck disable=SC2016 # expanded in the guest
    ssh_vm 'sudo pacman -U --noconfirm /tmp/*.pkg.tar.zst >/dev/null && echo "installed: $(ls /tmp/*.pkg.tar.zst | xargs -n1 basename | tr "\n" " ")"' ;;
  disk) down; rm -f "$vm/extra.qcow2"; qemu-img create -q -f qcow2 "$vm/extra.qcow2" "${2:-20G}"; up ;;
  shot)
    out=$(realpath -m "${2:?usage: ci/vm.sh shot FILE.png}")
    python3 -I -c 'import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])
s.sendall(("screendump %s -f png\n" % sys.argv[2]).encode()); time.sleep(1)' "$vm/monitor.sock" "$out"
    sleep 1; ls -la "$out" ;;
  down) down ;;
  reset) down; rm -f "$vm/disk.qcow2" "$vm/extra.qcow2" ;;
  *) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
