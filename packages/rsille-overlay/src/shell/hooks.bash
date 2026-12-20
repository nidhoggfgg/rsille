# Loaded by bash --rcfile in place of ~/.bashrc. Builds of bash that read a
# system bashrc still read it before this file.
[[ -r ~/.bashrc ]] && source ~/.bashrc

__rsille_overlay_send() {
  builtin printf '%s' "$1" >&@{EVENT_FD}@ 2>/dev/null
}

# Expanded through PS0 in a subshell, after a non-empty line is read and
# added to history, just before it runs.
__rsille_overlay_exec() {
  local line
  if (( $# )); then
    # fc does not yet expose the current entry in a Bash 3 DEBUG trap.
    line=$(HISTTIMEFORMAT= builtin history 1)
    line=${line#"${line%%[![:space:]]*}"}
    line=${line#* }
    line=${line:-$1}
  else
    line=$(HISTTIMEFORMAT= builtin fc -ln -0 2>/dev/null)
  fi
  line=${line#"${line%%[![:space:]]*}"}
  @{OUTPUT_START}@
  @{CWD}@
  __rsille_overlay_send "x${line:0:4097}"
}

__rsille_overlay_prompt() {
  local result=$?
  __rsille_overlay_ready=
  if [[ -n ${__rsille_overlay_ran-} ]]; then
    __rsille_overlay_ran=
    @{OUTPUT_END}@
    __rsille_overlay_send "d$result"
  fi
  @{PROMPT_START}@
  @{CWD}@
  __rsille_overlay_send p
  return $result
}

PROMPT_COMMAND="__rsille_overlay_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
    # The subscript marks a command as started in the interactive shell.
    PS0="${PS0-}"'${__rsille_overlay_null[__rsille_overlay_ran=1]-}$(__rsille_overlay_exec)'
elif [[ -z $(trap -p DEBUG) ]]; then
    # Before Bash 4.4 (including macOS /bin/bash), PS0 is never expanded.
    # Arm after the user's prompt hooks and report only the first command.
    __rsille_overlay_debug() {
        if [[ -n ${__rsille_overlay_ready-} && $1 != __rsille_overlay_prompt ]]; then
            __rsille_overlay_ready=
            __rsille_overlay_ran=1
            __rsille_overlay_exec "$1"
        fi
    }
    PROMPT_COMMAND="$PROMPT_COMMAND;__rsille_overlay_ready=1"
    trap '__rsille_overlay_debug "$BASH_COMMAND"' DEBUG
fi
