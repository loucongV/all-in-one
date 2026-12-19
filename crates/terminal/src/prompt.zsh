# Zsh reads .zshrc from ZDOTDIR. Use a private directory only until startup.
set -e
startup=$(mktemp -d "${TMPDIR:-/tmp}/aio-zsh.XXXXXXXXXX") || exit 1
trap 'rm -f -- "$startup/.zshrc"; rmdir -- "$startup"' EXIT
cat > "$startup/.zshrc" <<'AIO_ZSH'
[[ $ZDOTDIR == "$AIO_STARTUP" && $AIO_STARTUP == */aio-zsh.* ]] || return 1
command rm -f -- "$AIO_STARTUP/.zshrc"
command rmdir -- "$AIO_STARTUP"
if [[ -n $AIO_ZDOTDIR ]]; then
    export ZDOTDIR=$AIO_ZDOTDIR
else
    unset ZDOTDIR
fi
unset AIO_ZDOTDIR AIO_STARTUP
[[ -r ${ZDOTDIR:-$HOME}/.zshenv ]] && source "${ZDOTDIR:-$HOME}/.zshenv"
[[ -r ${ZDOTDIR:-$HOME}/.zshrc ]] && source "${ZDOTDIR:-$HOME}/.zshrc"

__aio_prompt() {
    PROMPT='%B%F{12}%K{0} AIO %k%f%b %F{7}%2~%f %(?.%F{2}>.%F{1}%? >)%f '
    RPROMPT=''
}
precmd_functions+=(__aio_prompt)
AIO_ZSH
export AIO_ZDOTDIR=$ZDOTDIR
export AIO_STARTUP=$startup
export ZDOTDIR=$startup
exec "$1" -i
