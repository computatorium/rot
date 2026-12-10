if [[ -z $WAYLAND_DISPLAY && $XDG_VTNR == 1 ]] && ! grep -Fqa 'accessibility=' /proc/cmdline; then
    rot-wm
fi
