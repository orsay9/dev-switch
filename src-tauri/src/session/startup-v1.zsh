# >>> DevSwitch zsh v1 >>>
if [[ -o interactive && -x "$HOME/Library/Application Support/app.devswitch.demo/session/zsh-bridge" ]]; then
  () {
    emulate -L zsh
    setopt localoptions noxtrace
    local _ds_action _ds_key _ds_value
    while IFS= read -r -d '' _ds_action && IFS= read -r -d '' _ds_key && IFS= read -r -d '' _ds_value; do
      [[ $_ds_key == [a-zA-Z_]* && $_ds_key != *[^a-zA-Z0-9_]* && $_ds_key != _ds_* ]] || continue
      # Never assign to special parameters, arrays, integers or shell locals.
      [[ -z ${parameters[$_ds_key]-} || ${parameters[$_ds_key]} == scalar-export ]] || continue
      case $_ds_action in
        set) builtin typeset -gx -- "$_ds_key=$_ds_value" ;;
        unset) builtin unset -- "$_ds_key" ;;
      esac
    done < <("$HOME/Library/Application Support/app.devswitch.demo/session/zsh-bridge" --zsh-env 2>/dev/null)
  }
fi
# <<< DevSwitch zsh v1 <<<
