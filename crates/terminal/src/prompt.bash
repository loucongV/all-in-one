# Loaded only by the interactive Bash instance in this pane.
if [[ -r ~/.bashrc ]]; then
    source ~/.bashrc
fi

# Starship stores existing hooks (e.g. zoxide) before installing its own prompt.
if [[ ${PROMPT_COMMAND-} == starship_precmd ]]; then
    PROMPT_COMMAND=${STARSHIP_PROMPT_COMMAND-}
fi

__aio_capture_status() {
    __aio_status=$?
    return "$__aio_status"
}

__aio_prompt() {
    local marker='\[\e[32m\]>'
    if (( __aio_status != 0 )); then
        marker="\[\e[31m\]$__aio_status >"
    fi
    PS1='\[\e[1;94;40m\] AIO \[\e[0;37m\] \w '"$marker"'\[\e[0m\] '
    PS2='\[\e[90m\]    >\[\e[0m\] '
}

PROMPT_DIRTRIM=2
# Bash 5.1 executes each array entry separately. Earlier versions use a string.
if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )); then
    PROMPT_COMMAND=(__aio_capture_status "${PROMPT_COMMAND[@]}" __aio_prompt)
else
    PROMPT_COMMAND=$'__aio_capture_status\n'"${PROMPT_COMMAND-}"$'\n__aio_prompt'
fi
