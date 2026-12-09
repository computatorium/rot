PROMPT='%F{8}%~%f %# '
autoload -Uz compinit && compinit -d "${XDG_CACHE_HOME:-$HOME/.cache}/zcompdump"
[ -r "${XDG_STATE_HOME:-$HOME/.local/state}/rot/theme/fzf/fzf.sh" ] && . "${XDG_STATE_HOME:-$HOME/.local/state}/rot/theme/fzf/fzf.sh"
