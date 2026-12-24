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

__aio_start() { printf '\033]133;C\007' }
__aio_finish() {
    local code=$?
    printf '\033]133;D;%d\007' "$code"
    return "$code"
}
preexec_functions+=(__aio_start)
precmd_functions=(__aio_finish "${precmd_functions[@]}")
if [[ @STYLE@ == minimal ]]; then
    __aio_minimal() {
        PROMPT='%F{4}%2~%f %F{2}❯%f '
        RPROMPT=''
    }
    precmd_functions+=(__aio_minimal)
fi
AIO_ZSH
export AIO_ZDOTDIR=$ZDOTDIR
export AIO_STARTUP=$startup
export ZDOTDIR=$startup
exec "$1" -i
