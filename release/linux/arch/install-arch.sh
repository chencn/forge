#!/usr/bin/env bash
set -euo pipefail

fail() { printf '%s\n' "$*" >&2; exit 1; }

# Arch Linux 和基于它的发行版：ID 是 arch，或 ID_LIKE 里有 arch（EndeavourOS、Omarchy 等），
# 或者装着 Arch 的 filesystem 包（/etc/arch-release）；CachyOS 的 os-release 没有 ID_LIKE。
arch_based() {
  [[ ${ID:-} == arch || ${ID:-} == cachyos || -e /etc/arch-release ]] && return
  local like
  for like in ${ID_LIKE:-}; do
    [[ $like == arch || $like == archlinux ]] && return
  done
  return 1
}

expected_fingerprint='@WINC_ARCH_SIGNING_FINGERPRINT@'
repo=deeix-ai-winc
base_url=https://winc.si/releases/arch
pacman_config=/etc/pacman.conf
repo_config=/etc/pacman.d/$repo.conf
include_line="Include = $repo_config"

(($# == 0)) || fail '用法：sudo bash install-arch.sh'
((EUID == 0)) || fail '请使用 sudo bash install-arch.sh'
machine=$(uname -m)
[[ $machine == x86_64 || $machine == aarch64 ]] ||
  fail 'Winc 的 Arch 软件源当前支持 x86_64 和 aarch64'
. /etc/os-release
arch_based ||
  fail '此安装脚本适用于 Arch Linux 及基于它的发行版（如 CachyOS、Omarchy、Arch Linux ARM）'
[[ $expected_fingerprint =~ ^[0-9A-F]{40}$ ]] || fail '请从 Winc 官网下载正式安装脚本'
for command in curl gpg pacman pacman-key pacman-conf flock; do
  command -v "$command" >/dev/null || fail "缺少命令 $command"
done
# 只有本机架构时仓库地址用 $arch；还列着 x86_64_v3 等（如 CachyOS）时 $arch 会展开成别的值，
# 地址固定为本机架构。
architectures=$(pacman-conf --config "$pacman_config" Architecture)
if [[ $architectures == "$machine" ]]; then
  server_url=$base_url/\$arch
else
  [[ -z $architectures ]] || grep -Fxq "$machine" <<< "$architectures" ||
    fail "pacman 的 Architecture 必须允许 $machine，请检查 /etc/pacman.conf"
  server_url=$base_url/$machine
fi

workdir=$(mktemp -d)
trap 'rm -rf -- "$workdir"' EXIT
download() {
  curl --proto '=https' --proto-redir '=https' --tlsv1.2 --fail --silent --show-error --location \
    --connect-timeout 15 --max-time 60 --output "$workdir/${1##*/}" "$base_url/$1"
}
download winc-arch.asc
download "$machine/$repo.db"
download "$machine/$repo.db.sig"

mkdir -m 0700 "$workdir/verify"
verify_gpg=(gpg --no-options --homedir "$workdir/verify" --batch --no-auto-key-retrieve --no-auto-key-import)
fingerprints=$("${verify_gpg[@]}" --with-colons --show-keys "$workdir/winc-arch.asc" |
  awk -F: '$1 == "pub" {primary=1} $1 == "fpr" && primary {print $10; primary=0}')
[[ $fingerprints == "$expected_fingerprint" ]] || fail 'Winc 发布公钥指纹不符'
"${verify_gpg[@]}" --import "$workdir/winc-arch.asc"
"${verify_gpg[@]}" --verify "$workdir/$repo.db.sig" "$workdir/$repo.db"

# 从同一次配置检查到 pacman 完成，避免两个安装进程重复写入 Include。
exec 9>/run/lock/$repo-install.lock
flock -n 9 || fail '另一个 Winc 安装进程正在运行'
cat > "$workdir/repo.conf" <<EOF
[$repo]
SigLevel = Required TrustedOnly
Server = $server_url
EOF
[[ ! -L $repo_config ]] || fail "仓库配置是符号链接 $repo_config"
include_count=$(awk -v path="$repo_config" '
  /^[[:blank:]]*Include[[:blank:]]*=/ {
    sub(/^[^=]*=[[:blank:]]*/, "")
    sub(/[[:space:]]+$/, "")
    if ($0 == path) count++
  }
  END {print count+0}
' "$pacman_config")
if [[ -e $repo_config ]] && ! cmp -s "$repo_config" "$workdir/repo.conf"; then
  # 地址固定为本机架构时，已启用的、写着 $arch 的旧配置仍需通过下方的实际地址和签名设置检查。
  [[ $server_url == "$base_url/$machine" && $include_count == 1 ]] &&
    cmp -s "$repo_config" <(sed "s|/$machine\$|/\$arch|" "$workdir/repo.conf") ||
    fail "已有冲突的仓库配置 $repo_config"
fi
repos=$(pacman-conf --config "$pacman_config" --repo-list)
if grep -Fxq "$repo" <<< "$repos"; then
  server=$(pacman-conf --config "$pacman_config" --repo "$repo" Server)
  siglevel=$(pacman-conf --config "$pacman_config" --repo "$repo" SigLevel)
  usage=$(pacman-conf --config "$pacman_config" --repo "$repo" Usage)
  [[ $include_count == 1 && -f $repo_config && $server == "$base_url/$machine" &&
     $siglevel == $'PackageRequired\nPackageTrustedOnly\nDatabaseRequired\nDatabaseTrustedOnly' && $usage == All ]] ||
    fail "已有冲突的 [$repo] 仓库配置"
elif [[ $include_count != 0 ]]; then
  fail "已有失效或重复的 $include_line"
fi

pacman-key --init
pacman-key --add "$workdir/winc-arch.asc"
pacman-key --lsign-key "$expected_fingerprint"
if [[ ! -e $repo_config ]]; then
  install -m0644 "$workdir/repo.conf" "$repo_config"
fi
# pacman 从第一个提供该包的仓库安装和升级，而 Arch 官方仓库同样提供 winc，因此 Include 须位于
# pacman.conf 的第一个仓库之前，位置不符时移至该处。
if [[ $include_count == 0 || $(head -n 1 <<< "$repos") != "$repo" ]]; then
  awk -v path="$repo_config" -v line="$include_line" '
    /^[[:blank:]]*Include[[:blank:]]*=/ {
      value = $0
      sub(/^[^=]*=[[:blank:]]*/, "", value)
      sub(/[[:space:]]+$/, "", value)
      if (value == path) next
    }
    !placed && /^[[:blank:]]*\[/ && !/^[[:blank:]]*\[options\]/ {print line "\n"; placed = 1}
    {print}
    END {if (!placed) print "\n" line}
  ' "$pacman_config" > "$workdir/pacman.conf"
  [[ $(pacman-conf --config "$workdir/pacman.conf" --repo-list | head -n 1) == "$repo" ]] ||
    fail "无法将 [$repo] 放在 $pacman_config 的第一个仓库之前"
  # 先在同一目录写入临时文件再整体替换，中途失败时 pacman.conf 保持原样。
  config_file=$(readlink -f "$pacman_config")
  staged=$(mktemp "$config_file.XXXXXX")
  cat "$workdir/pacman.conf" > "$staged"
  chmod --reference="$config_file" "$staged"
  chown --reference="$config_file" "$staged"
  mv -f "$staged" "$config_file"
fi
pacman -Syu --needed "$repo/winc"
