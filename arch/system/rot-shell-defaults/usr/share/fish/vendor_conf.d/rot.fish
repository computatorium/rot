set -g fish_greeting
set -gx BAT_THEME ansi
set -l fzf_theme (set -q XDG_STATE_HOME; and echo $XDG_STATE_HOME; or echo $HOME/.local/state)/rot/theme/fzf/fzf.fish
test -r $fzf_theme; and source $fzf_theme
