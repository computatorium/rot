PS1='\[\e[2m\]\w\[\e[0m\] \$ '
[ -r /usr/share/bash-completion/bash_completion ] && . /usr/share/bash-completion/bash_completion
[ -r "${XDG_STATE_HOME:-$HOME/.local/state}/rot/theme/fzf/fzf.sh" ] && . "${XDG_STATE_HOME:-$HOME/.local/state}/rot/theme/fzf/fzf.sh"
