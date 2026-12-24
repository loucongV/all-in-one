# Source the interactive profile before installing the invisible OSC 133 hooks.
if [[ -r ~/.bashrc ]]; then
    source ~/.bashrc
fi

if [[ @STYLE@ == minimal ]]; then
    if [[ ${PROMPT_COMMAND-} == starship_precmd ]]; then
        PROMPT_COMMAND=${STARSHIP_PROMPT_COMMAND-}
    fi
    PROMPT_DIRTRIM=2
    __aio_minimal() {
        PS1='\[\e[34m\]\w \[\e[32m\]❯\[\e[0m\] '
        PS2='\[\e[90m\]  >\[\e[0m\] '
    }
    PROMPT_COMMAND="${PROMPT_COMMAND-}"$'\n__aio_minimal'
fi

# PS0 runs only after Bash accepts a command, not on an empty Enter or Ctrl+C.
if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
    PS0+=$'\e]133;C\a'
    __aio_finish() {
        local code=$?
        printf '\e]133;D;%d\a' "$code"
        return "$code"
    }
    if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )); then
        PROMPT_COMMAND=(__aio_finish "${PROMPT_COMMAND[@]}")
    else
        PROMPT_COMMAND=$'__aio_finish\n'"${PROMPT_COMMAND-}"
    fi
fi
