# Bash 和 Zsh 的远端打开命令：解析路径和行列号，通过终端发送打开请求。

# 读取正十进制数，去掉前导零，最大值为 u64::MAX。
_winc_open_number() {
  builtin local LC_ALL=C number
  case $1 in ''|*[!0123456789]*) return 1 ;; esac
  number=${1#"${1%%[!0]*}"}
  [[ -n $number && ${#number} -le 20 ]] || return 1
  # shell 的算术只有 64 位有符号整数：20 位的数按字符串与 2^64 比较，位数相同时结果一致。
  [[ ${#number} -lt 20 || $number < 18446744073709551616 ]] || return 1
  builtin printf '%s' "$number"
}

# 多读一个字节判断是否超限，超限时将临时文件截断至 256 MiB。
_winc_open_stdin() {
  builtin local size
  builtin command head -c 268435457 >| "$1" || return 1
  size=$(builtin command wc -c < "$1") || return 1
  if [[ $size -gt 268435456 ]]; then
    builtin command dd if=/dev/null of="$1" bs=1048576 seek=256 2>/dev/null || return 1
    builtin printf 'winc: standard input truncated to 256 MiB\n' >&2
  fi
}

# 解析路径和行列号，通过终端发送打开请求。
function winc {
  if [[ -n ${ZSH_VERSION-} ]]; then builtin emulate -L zsh; fi
  builtin local arg target_path prefix number line col kind code=0
  builtin local ancestor rest part resolved REPLY _winc_reply
  builtin local stdin_file=
  builtin local -a cd_options
  cd_options=(-P)
  if [[ -n ${ZSH_VERSION-} ]]; then cd_options=(-q -P); fi
  if (( $# == 0 )); then
    builtin printf '%s\n' 'Usage: winc <path[:line[:col]]|-> ...'
    return 0
  fi

  for arg in "$@"; do
    if [[ $arg == - ]]; then
      [[ -z $stdin_file ]] || continue
      if [[ ${TMPDIR-} == *[[:cntrl:]]* ]] ||
        ! stdin_file=$(builtin command mktemp -- "${TMPDIR:-/tmp}/winc.XXXXXXXXXX"); then
        builtin printf 'winc: could not create temporary file\n' >&2
        return 1
      fi
      if ! _winc_open_stdin "$stdin_file"; then
        builtin command rm -f -- "$stdin_file"
        builtin printf 'winc: could not save standard input\n' >&2
        return 1
      fi
      arg=$stdin_file
    fi
    # 控制字符会混入 OSC 序列；引号中的 `~` 未经 shell 展开，按主目录处理。
    if [[ -z $arg || $arg == *[[:cntrl:]]* ]]; then
      builtin printf 'winc: invalid path\n' >&2
      code=1
      continue
    fi
    target_path=$arg line=0 col=0 kind=file
    case $target_path in
      '~'|'~/'*) target_path=$HOME${target_path#\~} ;;
    esac

    # 名称含 `:` 的现存路径按原名打开；否则把末尾的 `:行` 或 `:行:列` 解析为位置。
    if [[ ! -e $target_path && $target_path == *:* ]]; then
      prefix=${target_path%:*}
      if [[ -n $prefix ]] && number=$(_winc_open_number "${target_path##*:}"); then
        target_path=$prefix line=$number
        if [[ $prefix == *:* && -n ${prefix%:*} ]] && number=$(_winc_open_number "${prefix##*:}"); then
          target_path=${prefix%:*} col=$line line=$number
        fi
      fi
    fi
    if [[ -d $target_path ]]; then
      kind=dir line=0 col=0
    elif [[ $target_path == */ ]]; then
      builtin printf 'winc: no such directory: %s\n' "$arg" >&2
      code=1
      continue
    fi

    # 不存在的路径无法 `cd`：取最近的现存上级目录的真实路径，再拼回其余路径段。
    # `cd` 在子 shell 中执行，不改变当前目录；末尾的 `.` 保留命令替换会删去的换行。
    [[ $target_path == /* ]] || target_path=$PWD/$target_path
    ancestor=$target_path rest=
    while [[ ! -d $ancestor ]]; do
      rest=/${ancestor##*/}$rest
      ancestor=${ancestor%/*}
      ancestor=${ancestor:-/}
    done
    if ! resolved=$(CDPATH= builtin cd "${cd_options[@]}" -- "$ancestor" >/dev/null 2>&1 && builtin pwd -P && builtin printf .); then
      builtin printf 'winc: could not resolve: %s\n' "$arg" >&2
      code=1
      continue
    fi
    resolved=${resolved%$'\n.'}
    while [[ -n $rest ]]; do
      rest=${rest#/}
      part=${rest%%/*}
      rest=${rest#"$part"}
      case $part in
        ''|.) ;;
        ..) resolved=${resolved%/*}; resolved=${resolved:-/} ;;
        *) resolved=${resolved%/}/$part ;;
      esac
    done
    if [[ $resolved == *[[:cntrl:]]* ]]; then
      builtin printf 'winc: invalid path\n' >&2
      code=1
      continue
    fi

    # 写入 `/dev/tty`：标准输出被重定向时请求仍发给终端。
    _winc_urlencode "$resolved"
    builtin printf '\033]777;winc-open;nonce=%s;%s;%s;%s;%s\a' \
      "$_winc_nonce" "$kind" "$line" "$col" "${_winc_reply:-$REPLY}" >/dev/tty || code=1
  done
  return "$code"
}
