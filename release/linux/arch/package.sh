#!/usr/bin/env bash
set -euo pipefail

target=${1:?缺少 Rust 目标平台}
cd "$(dirname "$0")/../../.."
source release/linux/target.sh
version=$(node release/common/version.mjs)
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "跳过非稳定版本 $version 的 Arch 打包"
  exit 0
fi

release_dir="target/$target/release"
workdir=$(mktemp -d)
rootfs=
trap 'rm -rf -- "$workdir" ${rootfs:+"$rootfs"}' EXIT
install -m755 "$release_dir/forge" "$workdir/winc"
install -m755 "$release_dir/winc-pty" -t "$workdir"
install -m644 release/linux/arch/PKGBUILD release/linux/winc.desktop release/linux/winc-url-handler.desktop \
  release/linux/winc.xml crates/winc-app/assets/file-icons/project.svg \
  "$release_dir/bundle/icons/winc.png" -t "$workdir"
# Forge 不带 LICENSE/NOTICE（既定决定）；存在才带上，缺失不报错。
for doc in LICENSE NOTICE; do
  if [ -f "$doc" ]; then install -m644 "$doc" -t "$workdir"; fi
done
install -m644 release/linux/file-manager/* -t "$workdir"

case "$machine" in
  x86_64) image=archlinux:base-devel ;;
  aarch64)
    # Arch Linux ARM 没有官方容器镜像：下载官方 rootfs，按构建系统的公钥指纹验证签名后导入。
    # 容器用不到内核，先移除它，避免升级时生成 initramfs；容器里没有 Landlock，pacman 关闭
    # 文件系统沙箱。
    image=winc-archlinuxarm:base-devel
    key=68B3537F39A313B3E574D06777193F152BDBE6A6
    url=http://os.archlinuxarm.org/os/ArchLinuxARM-aarch64-latest.tar.gz
    rootfs=$(mktemp -d)
    # 下载地址会跳转到随机镜像，个别镜像几乎不传数据：30 秒内低于 100 KB/s 即放弃，重试时换镜像。
    curl --fail --silent --show-error --location --retry 5 --connect-timeout 15 \
      --speed-limit 102400 --speed-time 30 \
      --output "$rootfs/rootfs.tar.gz" "$url" --output "$rootfs/rootfs.tar.gz.sig" "$url.sig"
    mkdir -m 0700 "$rootfs/gnupg"
    gpg=(gpg --no-options --homedir "$rootfs/gnupg" --batch)
    "${gpg[@]}" --keyserver hkps://keyserver.ubuntu.com --recv-keys "$key"
    "${gpg[@]}" --status-fd 1 --verify "$rootfs/rootfs.tar.gz.sig" "$rootfs/rootfs.tar.gz" |
      awk -v key="$key" '$2 == "VALIDSIG" && $NF == key {valid=1} END {exit !valid}' ||
      { echo "Arch Linux ARM rootfs 的签名无效" >&2; exit 1; }
    docker import "$rootfs/rootfs.tar.gz" winc-archlinuxarm:rootfs
    docker build --tag "$image" - <<'EOF'
FROM winc-archlinuxarm:rootfs
RUN pacman-key --init && pacman-key --populate archlinuxarm \
  && sed -i 's/^#DisableSandboxFilesystem$/DisableSandboxFilesystem/' /etc/pacman.conf \
  && grep -qx DisableSandboxFilesystem /etc/pacman.conf \
  && pacman -Rdd --noconfirm linux-aarch64 \
  && pacman -Syu --noconfirm --needed base-devel \
  && pacman -Scc --noconfirm
EOF
    ;;
esac
package="winc-$version-1-$machine.pkg.tar.zst"
# 宿主机已经编译完毕。打包容器只封装文件，运行依赖由下方的安装验证检查。Arch Linux ARM 的
# makepkg 默认生成 .pkg.tar.xz，这里统一为 .pkg.tar.zst。
docker run --rm --network none --user "$(id -u):$(id -g)" \
  --env HOME=/work --env "WINC_ARCH_VERSION=$version" --env PKGEXT=.pkg.tar.zst \
  --volume "$workdir:/work" --workdir /work "$image" \
  makepkg --nodeps --nosign

docker run --rm --volume "$workdir:/work:ro" "$image" bash -euc '
  pacman -Syu --noconfirm
  pacman -U --noconfirm "/work/$1"
  test "$(pacman -Q winc)" = "winc $2-1"
  test "$(winc --version)" = "forge $2"
  test -x /usr/bin/winc-pty
  test -f /usr/share/kio/servicemenus/winc-open-folder.desktop
  grep -qx "MimeType=x-scheme-handler/forge;" /usr/share/applications/winc-url-handler.desktop
  test -f /usr/share/mime/packages/winc.xml
  test -f /usr/share/icons/hicolor/scalable/mimetypes/application-x-forge-project.svg
  test -f /usr/share/nemo/actions/winc-open-current-folder.nemo_action
' bash "$package" "$version"

install -Dm644 "$workdir/$package" "$release_dir/bundle/arch/forge-$version-1-$machine.pkg.tar.zst"
