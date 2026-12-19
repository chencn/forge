//! 打包（`cargo xtask dmg`）：macOS 的 winc.app 和安装用的 dmg，含应用图标、dmg 窗口的背景和布局。

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::{build_release, root, run, sparkle};

#[cfg(unix)]
mod finder;

/// 应用的标识。
///
/// 系统按这个标识区分应用（权限、默认打开方式、Launch Services）。
const BUNDLE_ID: &str = "com.deeix.winc";

/// 应用的显示名：菜单栏、访达、程序坞、「打开方式」和更新窗口里写的名字，也是 dmg 的卷名。
///
/// 应用包（`winc.app`）、可执行文件和命令行命令仍是小写的 `winc`；访达按 `CFBundleDisplayName`
/// 显示应用的名字，不显示包名。
const APP_NAME: &str = "Winc";

/// 构建 release，组成临时签名（ad-hoc）的 `target/release/bundle/winc.app`，返回路径和版本号。
///
/// 应用包里有主程序、终端的辅助进程 `winc-pty`、`Sparkle.framework` 和图标。`target` 是 Rust 的
/// 目标（`aarch64-apple-darwin` 或 `x86_64-apple-darwin`，在 Apple 芯片上交叉编译 Intel 版），
/// 为 `None` 时构建本机架构。两种架构各出一个安装包、各有自己的 appcast（`SUFeedURL` 由
/// `sparkle::UpdateConfig::plist_entries` 按架构生成）；分发前由发布者用 Developer ID 重新签名。
///
/// # Errors
///
/// 不在 macOS 上、目标不认识、构建或签名失败时返回原因。
pub fn app(target: Option<&str>, prebuilt: bool) -> Result<(PathBuf, String), String> {
    if !cfg!(target_os = "macos") {
        return Err("应用包只能在 macOS 上做".into());
    }
    let arch = match target {
        None => mac_arch(std::env::consts::ARCH),
        Some("aarch64-apple-darwin") => "arm64",
        Some("x86_64-apple-darwin") => "x86_64",
        Some(other) => {
            return Err(format!(
                "不认识的目标 {other}（aarch64-apple-darwin 或 x86_64-apple-darwin）"
            ));
        }
    };
    if !prebuilt {
        build_release(target.as_slice())?;
    }
    let io = |e: std::io::Error| e.to_string();
    let release = root().join("target/release");
    // 指定了目标时，程序在 target/<目标>/release 下。
    let built = target.map_or_else(
        || release.clone(),
        |t| root().join("target").join(t).join("release"),
    );
    let bundle = built.join("bundle");
    let version = winc_version::VERSION;
    let app = bundle.join("winc.app");
    let _ = std::fs::remove_dir_all(&bundle);
    let contents = app.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS")).map_err(io)?;
    std::fs::create_dir_all(contents.join("Resources")).map_err(io)?;
    // 终端模块的辅助进程和主程序放在一起，主程序按自身旁边的位置查找辅助进程。
    let helper = contents.join("MacOS/winc-pty");
    std::fs::copy(built.join("winc"), contents.join("MacOS/winc")).map_err(io)?;
    std::fs::copy(built.join("winc-pty"), &helper).map_err(io)?;
    // 主程序不链接 Sparkle，运行时从 `Contents/Frameworks` 加载；没有更新配置时也带着。
    sparkle::embed(&contents)?;
    let updates = sparkle::UpdateConfig::load();
    // 图标必须在签名之前放进去：签名会封存 Resources 里的全部文件。
    let icon = contents.join("Resources").join(format!("{ICON_NAME}.icns"));
    app_icon(&bundle, &icon)?;
    let has_icon_catalog = app_icon_assets(&bundle, &contents.join("Resources/Assets.car"))?;
    let project = contents
        .join("Resources")
        .join(format!("{PROJECT_ICON}.icns"));
    project_icon(&bundle, &project)?;
    std::fs::write(
        contents.join("Info.plist"),
        info_plist(version, &updates, arch, has_icon_catalog),
    )
    .map_err(io)?;
    std::fs::write(contents.join("PkgInfo"), "APPL????").map_err(io)?;
    write_services_menu(&contents.join("Resources"))?;
    // 远端的服务进程：发布的构建记下了它们（`WINC_REMOTE_SERVERS`），连接时按需下载，不放进
    // 应用包。没有记下时（自己构建）放在 Resources 中，由应用的签名一并封存；macOS 的程序由链接器
    // 连同签名一起产出，上传到那台主机后直接运行。也没有构建过（`cargo xtask server`）时不带，这个
    // 应用包不能连接远端主机。
    let recorded = std::env::var_os("WINC_REMOTE_SERVERS").is_some();
    let mut servers = 0;
    for (_, name) in crate::server::PROGRAMS.iter().filter(|_| !recorded) {
        let built = crate::server::dir().join(name);
        if built.is_file() {
            std::fs::copy(&built, contents.join("Resources").join(name)).map_err(io)?;
            servers += 1;
        }
    }
    // 许可证和版权声明随程序分发，其中包括所用 CPUI 的声明。
    for name in ["LICENSE", "NOTICE"] {
        std::fs::copy(root().join(name), contents.join("Resources").join(name)).map_err(io)?;
    }

    // 可执行文件先单独签，应用的签名才包含它们（否则校验报未签名的子组件）。框架保留发布包
    // 自带的签名。
    run(Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&helper))?;
    run(Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&app))?;
    run(Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(&app))?;
    if !recorded && servers < crate::server::PROGRAMS.len() {
        println!("没有构建远端的服务进程（cargo xtask server）：这个应用包不能连接远端主机");
    }
    if !updates.enabled() {
        println!(
            "没有配置更新通道和公钥（WINC_UPDATE_CHANNELS、WINC_UPDATE_PUBLIC_KEY）：这个应用包不检查更新"
        );
    }
    Ok((app, version.to_owned()))
}

/// 返回 Rust 的架构名 `arch`（`std::env::consts::ARCH`）在 macOS 上的叫法：`arm64` 或 `x86_64`。
fn mac_arch(arch: &str) -> &str {
    match arch {
        "aarch64" => "arm64",
        other => other,
    }
}

/// 返回安装包文件名中的架构：`arm64` 或 `x86_64`（按 `lipo -archs` 的结果）；主程序同时含两种
/// 架构时为 `universal`。
///
/// # Errors
///
/// `lipo` 运行失败或退出状态非零时返回原因。
pub fn app_arch(app: &Path) -> Result<String, String> {
    let output = Command::new("lipo")
        .arg("-archs")
        .arg(app.join("Contents/MacOS/winc"))
        .output()
        .map_err(|e| format!("无法运行 lipo：{e}"))?;
    if !output.status.success() {
        return Err(format!(
            "lipo 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let archs: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    Ok(match archs.as_slice() {
        [single] => single.clone(),
        _ => "universal".to_owned(),
    })
}

/// dmg 窗口内容区的宽和高（点）。
///
/// 取自调参：640 点宽的内容区里并排放两个图标及其名字，400 点高容纳图标、名字和箭头。
const WINDOW: (u32, u32) = (640, 400);
/// 标题栏的高度（点）。
///
/// 窗口大小记录含标题栏，所以写进去的高度要加上标题栏高度。该值随系统版本变化，
/// 这里按 winc 支持的系统版本的标准窗口标题栏高度取 28 点。
#[cfg(unix)]
const TITLE_BAR: u32 = 28;
/// 背景图的高度（点）：内容区高度加上 80 点余量。各版本系统的标题栏高度不同，
/// 内容区以外的部分也需要背景，因此比 `WINDOW` 高。
const BACKGROUND_HEIGHT: u32 = 480;
/// 窗口左上角在屏幕上的位置（横、纵坐标，点）；超出屏幕时会被移回可见范围。
#[cfg(unix)]
const WINDOW_AT: (u32, u32) = (200, 120);
/// 图标的大小（点）；两个图标中心相距 320 点，图标加上名字的宽度小于该间距。
#[cfg(unix)]
const ICON_SIZE: f64 = 128.0;
/// 图标下面名字的字号（点）。
#[cfg(unix)]
const TEXT_SIZE: f64 = 12.0;
/// winc.app 的图标中心（内容区坐标，点）。
///
/// 比内容区的正中稍高，连同下面的名字整体在视觉上居中。
const APP_AT: (u32, u32) = (160, 186);
/// 「应用程序」替身的图标中心；背景上的箭头画在两个图标正中间。
const APPLICATIONS_AT: (u32, u32) = (480, 186);
/// 构建 release 版 `winc.app` 和 `.dmg`，只在 macOS 上可用。
///
/// 签名是本机临时签名（ad-hoc），没有公证，从网上下载的副本首次打开需要用户放行。`signed` 是
/// 已经用 Developer ID 签好名的 winc.app：给出时不构建、不重新签名，校验后原样装进 dmg。
///
/// # Errors
///
/// 构建失败、`signed` 的签名无效、打包用的系统工具执行失败时返回错误描述。
pub fn dmg(signed: Option<&Path>, output: Option<&Path>) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("dmg 只能在 macOS 上打".into());
    }

    let release = root().join("target/release");
    let io = |e: std::io::Error| e.to_string();
    let bundle = release.join("bundle");

    let (app, version) = match signed {
        Some(app) => {
            run(Command::new("codesign")
                .args(["--verify", "--strict", "--deep"])
                .arg(app))?;
            (app.to_path_buf(), bundle_version(app)?)
        }
        None => app(None, false)?,
    };
    let arch = app_arch(&app)?;
    // 卷图标用应用里的图标。
    let icon = app
        .join("Contents/Resources")
        .join(format!("{ICON_NAME}.icns"));

    // dmg：先做一个可写的空白镜像，挂载后放入内容、写好窗口布局；卸载后压到最小，
    // 再转成压缩的只读镜像。窗口布局里的背景图要按挂载着的卷上的文件编号来指，所以不能事先像
    // 普通文件那样放好再整个做成镜像。
    let work = bundle.join("dmg-work");
    std::fs::create_dir_all(&work).map_err(io)?;
    let background = work.join("background.tiff");
    dmg_background(&work, &background)?;

    let writable = work.join("writable.dmg");
    // 留出余量放背景图、卷图标和文件系统自身的开销，空着的部分压缩后几乎不占空间。
    let megabytes = dir_size(&app).map_err(io)? / 1_048_576 + 16;
    run(Command::new("hdiutil")
        .args(["create", "-quiet", "-fs", "HFS+", "-volname", APP_NAME])
        .args(["-size", &format!("{megabytes}m")])
        .arg(&writable))?;
    // 挂到自己的目录上，不进 `/Volumes`：不和已经打开的 winc 镜像重名，也不出现在系统的卷列表中。
    let volume = work.join("volume");
    std::fs::create_dir_all(&volume).map_err(io)?;
    run(Command::new("hdiutil")
        .args([
            "attach",
            "-quiet",
            "-readwrite",
            "-noverify",
            "-noautoopen",
            "-nobrowse",
        ])
        .arg("-mountpoint")
        .arg(&volume)
        .arg(&writable))?;
    // 只在 macOS 上执行到这里（其他平台已在前面返回）；条件编译是为了在不支持这些工具的系统上
    // xtask 仍能编译通过。
    #[cfg(unix)]
    let filled = fill_volume(&volume, &app, &background, &icon);
    #[cfg(not(unix))]
    let filled: Result<(), String> = {
        let _ = (&background, &icon);
        Ok(())
    };
    // 填的过程中出错也要先卸载，再报错。
    detach(&volume)?;
    filled?;
    run(Command::new("hdiutil")
        .args(["resize", "-quiet", "-sectors", "min"])
        .arg(&writable))?;

    let image = output.map_or_else(
        || release.join(format!("winc-{version}-{arch}.dmg")),
        Path::to_path_buf,
    );
    if let Some(parent) = image.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let _ = std::fs::remove_file(&image);
    // LZFSE 压缩：macOS 10.11 起支持（winc 要求 11），比 zlib 解压快、压缩率也更高。
    run(Command::new("hdiutil")
        .args(["convert", "-quiet", "-format", "ULFO", "-o"])
        .arg(&image)
        .arg(&writable))?;
    std::fs::remove_dir_all(&work).map_err(io)?;
    run(Command::new("hdiutil")
        .args(["verify", "-quiet"])
        .arg(&image))?;

    let size = std::fs::metadata(&image).map_err(io)?.len() as f64 / 1_048_576.0;
    println!("{}", app.display());
    println!("{}  {size:.2} MB", image.display());
    Ok(())
}

/// 返回应用 `app` 的版本号（`Info.plist` 里的 `CFBundleShortVersionString`）。
///
/// # Errors
///
/// `PlistBuddy` 无法运行、读不到这一项时返回错误描述。
fn bundle_version(app: &Path) -> Result<String, String> {
    let output = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleShortVersionString"])
        .arg(app.join("Contents/Info.plist"))
        .output()
        .map_err(|e| format!("无法运行 PlistBuddy：{e}"))?;
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || version.is_empty() {
        return Err(format!("读不到 {} 的版本号", app.display()));
    }
    Ok(version)
}

/// 填充 dmg 的卷 `volume`（挂载着的根目录）：签好名的应用 `app`、「应用程序」的替身、
/// 背景图 `background`、卷图标 `icon`，以及窗口布局（`.DS_Store`）。
///
/// # Errors
///
/// 复制、写文件、`ditto` 等失败时返回原因。
#[cfg(unix)]
fn fill_volume(volume: &Path, app: &Path, background: &Path, icon: &Path) -> Result<(), String> {
    use finder::{Plist, Record, Value};

    let io = |e: std::io::Error| e.to_string();
    // `ditto` 原样保留签名和扩展属性。
    run(Command::new("ditto").arg(app).arg(volume.join("winc.app")))?;
    std::os::unix::fs::symlink("/Applications", volume.join("Applications")).map_err(io)?;
    let hidden = volume.join(".background");
    std::fs::create_dir(&hidden).map_err(io)?;
    let picture = hidden.join("background.tiff");
    std::fs::copy(background, &picture).map_err(io)?;
    // 卷图标用应用图标：挂载后在桌面和侧边栏中显示。
    let volume_icon = volume.join(".VolumeIcon.icns");
    std::fs::copy(icon, &volume_icon).map_err(io)?;
    // 卷根目录的 `.metadata_never_index` 使聚焦（Spotlight）不为挂载后的卷建立索引，卷中的
    // winc.app 不会经由索引登记为应用，「打开方式」等列表中不出现安装包内的副本。
    let never_index = volume.join(".metadata_never_index");
    std::fs::write(&never_index, b"").map_err(io)?;
    // 不给 winc.app 设「隐藏扩展名」：该标志存在包根目录的文件信息里，装到「应用程序」以后
    // `codesign --verify --strict` 会把这个标志当成多余的附加数据而判定签名无效。
    set_finder_flags(volume, HAS_CUSTOM_ICON)?;
    // 打开「显示隐藏文件」后仍不显示 `.background`、`.VolumeIcon.icns` 和
    // `.metadata_never_index`：这几个条目都置上 `hidden` 标志。
    run(Command::new("chflags")
        .arg("hidden")
        .arg(&hidden)
        .arg(&volume_icon)
        .arg(&never_index))?;

    let mount_point = format!("/Volumes/{APP_NAME}");
    let alias = finder::alias(volume, APP_NAME, &mount_point, &picture).map_err(io)?;
    let (x, y) = WINDOW_AT;
    let (w, h) = (WINDOW.0, WINDOW.1 + TITLE_BAR);
    // 窗口只留内容区：没有工具栏、边栏、路径栏、状态栏、标签栏。
    let window = finder::bplist(&[
        ("ContainerShowSidebar", Plist::Bool(false)),
        ("PreviewPaneVisibility", Plist::Bool(false)),
        ("ShowPathbar", Plist::Bool(false)),
        ("ShowSidebar", Plist::Bool(false)),
        ("ShowStatusBar", Plist::Bool(false)),
        ("ShowTabView", Plist::Bool(false)),
        ("ShowToolbar", Plist::Bool(false)),
        ("SidebarWidth", Plist::Int(0)),
        (
            "WindowBounds",
            Plist::Str(format!("{{{{{x}, {y}}}, {{{w}, {h}}}}}")),
        ),
    ]);
    // 图标视图：不自动排列，背景是图片（类型 2），名字在图标下面。
    let view = finder::bplist(&[
        ("arrangeBy", Plist::Str("none".into())),
        ("backgroundColorBlue", Plist::Real(1.0)),
        ("backgroundColorGreen", Plist::Real(1.0)),
        ("backgroundColorRed", Plist::Real(1.0)),
        ("backgroundImageAlias", Plist::Data(alias)),
        ("backgroundType", Plist::Int(2)),
        ("gridOffsetX", Plist::Real(0.0)),
        ("gridOffsetY", Plist::Real(0.0)),
        ("gridSpacing", Plist::Real(100.0)),
        ("iconSize", Plist::Real(ICON_SIZE)),
        ("labelOnBottom", Plist::Bool(true)),
        ("showIconPreview", Plist::Bool(true)),
        ("showItemInfo", Plist::Bool(false)),
        ("textSize", Plist::Real(TEXT_SIZE)),
        ("viewOptionsVersion", Plist::Int(1)),
    ]);
    let root = |code: &[u8; 4], value| Record {
        name: ".".into(),
        code: *code,
        value,
    };
    let store = finder::ds_store(vec![
        root(b"bwsp", Value::Blob(window)),
        root(b"icvp", Value::Blob(view)),
        // 用图标视图打开。
        root(b"vstl", Value::Type(*b"icnv")),
        root(b"vSrn", Value::Long(1)),
        Record::icon_at("winc.app", APP_AT),
        Record::icon_at("Applications", APPLICATIONS_AT),
    ])?;
    std::fs::write(volume.join(".DS_Store"), store).map_err(io)?;

    // 挂载期间系统可能已建了文件系统事件的日志目录，镜像中不需要。
    let _ = std::fs::remove_dir_all(volume.join(".fseventsd"));
    Ok(())
}

/// `FinderInfo` 中的「带自定义图标」标志位（位 10）。
///
/// 置位后卷使用 `.VolumeIcon.icns` 作为图标。
#[cfg(unix)]
const HAS_CUSTOM_ICON: u16 = 0x0400;

/// 把 `path` 的文件信息（扩展属性 `com.apple.FinderInfo`，32 字节）的标志设为 `flags`。
///
/// # Errors
///
/// `xattr` 执行失败时返回原因。
#[cfg(unix)]
fn set_finder_flags(path: &Path, flags: u16) -> Result<(), String> {
    let mut info = [0u8; 32];
    // 文件和目录的标志都在第 8、9 字节。
    info[8..10].copy_from_slice(&flags.to_be_bytes());
    let hex: String = info.iter().map(|b| format!("{b:02x}")).collect();
    run(Command::new("xattr")
        .args(["-wx", "com.apple.FinderInfo", &hex])
        .arg(path))
}

/// 卸载挂在 `volume` 上的镜像。
///
/// 刚写完文件时系统可能还占着卷，等待后重试，最后强制卸载。
///
/// # Errors
///
/// 强制卸载也失败时返回原因。
fn detach(volume: &Path) -> Result<(), String> {
    for _ in 0..5 {
        let status = Command::new("hdiutil")
            .args(["detach", "-quiet"])
            .arg(volume)
            .status()
            .map_err(|e| format!("无法运行 hdiutil：{e}"))?;
        if status.success() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    run(Command::new("hdiutil")
        .args(["detach", "-quiet", "-force"])
        .arg(volume))
}

/// 返回目录 `dir` 下所有文件的总字节数（不跟随符号链接）。
fn dir_size(dir: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            total += dir_size(&entry.path())?;
        } else if kind.is_file() {
            total += entry.metadata()?.len();
        }
    }
    Ok(total)
}

/// 画 dmg 窗口的背景：浅色的竖向渐变，两个图标正中间一个箭头。
///
/// 窗口有背景图时，系统不论外观总用深色文字绘制图标名称，所以背景用浅色。按 1 倍和 2 倍各画一张，
/// 用 `tiffutil` 合成一个 TIFF 写到 `output`，中间文件放在 `work` 下，完成后删除。
///
/// # Errors
///
/// 渲染、写文件、`tiffutil` 失败时返回原因。
fn dmg_background(work: &Path, output: &Path) -> Result<(), String> {
    let (w, h) = (WINDOW.0, BACKGROUND_HEIGHT);
    let fade = WINDOW.1;
    let (left, y) = APP_AT;
    let right = APPLICATIONS_AT.0;
    let x = (left + right) / 2;
    // 箭头长 64 点：杆从 x−32 到 x+32，头是两条 45° 的斜线，各伸出 12 点。
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="{fade}" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#FCFCFD"/>
      <stop offset="1" stop-color="#ECEEF2"/>
    </linearGradient>
  </defs>
  <rect width="{w}" height="{h}" fill="url(#bg)"/>
  <path d="M {x0} {y} H {x1} M {x2} {y0} L {x1} {y} L {x2} {y1}" fill="none"
        stroke="#9EA5B2" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##,
        x0 = x - 32,
        x1 = x + 32,
        x2 = x + 20,
        y0 = y - 12,
        y1 = y + 12,
    );
    let picture = winc_preview::svg::load(&svg, None, None)?;
    let one = work.join("background.png");
    let two = work.join("background@2x.png");
    write_png(&one, &picture.render(w, h))?;
    write_png(&two, &picture.render(w * 2, h * 2))?;
    // `tiffutil` 成功时也会报告写了几张图，只在失败时显示它的输出。
    let tiff = Command::new("tiffutil")
        .arg("-cathidpicheck")
        .arg(&one)
        .arg(&two)
        .arg("-out")
        .arg(output)
        .output()
        .map_err(|e| format!("无法运行 tiffutil：{e}"))?;
    if !tiff.status.success() {
        return Err(format!(
            "tiffutil 失败（{}）：{}",
            tiff.status,
            String::from_utf8_lossy(&tiff.stderr).trim()
        ));
    }
    let _ = std::fs::remove_file(&one);
    let _ = std::fs::remove_file(&two);
    Ok(())
}

/// 应用图标的源文件，相对 workspace 根目录。
const ICON_SOURCE: &str = "crates/winc-app/assets/icon.svg";

/// macOS 26 及以上版本的分层应用图标（Icon Composer 打包格式），相对 workspace 根目录。
const ICON_COMPOSER_SOURCE: &str = "crates/winc-app/assets/winc.icon";

/// 项目文件文档图标的源文件，相对 workspace 根目录：大图，以及边长不超过 40 像素时用的小图
/// （分界与 Windows 的文档图标相同）。
const PROJECT_ICON_SOURCES: [&str; 2] = [
    "crates/winc-app/assets/file-icons/project.svg",
    "crates/winc-app/assets/file-icons/project-small.svg",
];

/// 项目文件文档图标（`.icns`）的文件名（不含扩展名），即 `Info.plist` 中该类型的图标名。
const PROJECT_ICON: &str = "winc-project";

/// `ICON_SOURCE` 中图标底板的宽度，以 1024 × 1024 的画布计：Forge 分区 F 的底板占 256 单位画布
/// 中的 240，换算到 1024 画布为 960。
///
/// 底板接近铺满画布，Windows、Linux 的图标按原样使用；macOS 的图标缩小到 [`MACOS_ICON_TILE`]。
pub(crate) const ICON_TILE: f32 = 960.0;

/// macOS 应用图标中底板的边长（像素），以 1024 × 1024 的画布计。
///
/// 依据 Apple Design Resources 中的 macOS 应用图标模板：底板 824 × 824，四周各留 100，留白用于
/// 系统绘制的阴影。macOS 15 及更早的版本按原样显示图标，底板超出该尺寸时，程序坞中的显示尺寸
/// 大于按模板制作的图标。
pub(crate) const MACOS_ICON_TILE: f32 = 824.0;

/// `.icns` 的文件名（不含扩展名），也是 `Info.plist` 中 `CFBundleIconFile` 的值。
const ICON_NAME: &str = "winc";

/// `iconutil` 要求的图标尺寸：（文件名中的尺寸，倍率）。
///
/// 实际像素为两者之积。
const ICON_SIZES: [(u32, u32); 10] = [
    (16, 1),
    (16, 2),
    (32, 1),
    (32, 2),
    (128, 1),
    (128, 2),
    (256, 1),
    (256, 2),
    (512, 1),
    (512, 2),
];

/// 把 `ICON_SOURCE` 渲染成各个尺寸的 PNG，用 `iconutil` 合成 `.icns` 写到 `output`。
///
/// 每个尺寸都从矢量图直接渲染，不从大图缩小，小尺寸的边缘更清晰。中间文件放在 `work` 下的
/// `.iconset` 目录里，完成后删除。
///
/// # Errors
///
/// 读不到或解析不了 SVG、写文件失败、`iconutil` 失败时返回原因。
fn app_icon(work: &Path, output: &Path) -> Result<(), String> {
    let picture = load_svg(ICON_SOURCE)?;
    write_icns(work, ICON_NAME, output, |pixels| {
        macos_icon(&picture, pixels)
    })
}

/// 用 Xcode 的 `actool` 将 [`ICON_COMPOSER_SOURCE`] 编译成 `Assets.car` 写到 `output`，供 macOS
/// 26 及以上版本按默认、深色、透明和着色外观绘制 Liquid Glass 图标；旧版 macOS 仍回退到
/// [`app_icon`] 生成的 `.icns`。
///
/// 机器上未安装支持 `.icon` 的 `actool`（例如只装了命令行工具或旧版 Xcode）时跳过并返回
/// `Ok(false)`，不阻塞本地打包。
///
/// # Errors
///
/// 创建临时目录或复制生成的 `Assets.car` 失败时返回原因。
fn app_icon_assets(work: &Path, output: &Path) -> Result<bool, String> {
    let io = |e: std::io::Error| e.to_string();
    let source = root().join(ICON_COMPOSER_SOURCE);
    if !source.is_dir() {
        return Ok(false);
    }
    let stage = work.join("actool-out");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(io)?;
    let partial = stage.join("partial.plist");
    let status = Command::new("xcrun")
        .arg("actool")
        .arg(&source)
        .arg("--compile")
        .arg(&stage)
        .args([
            "--platform",
            "macosx",
            "--minimum-deployment-target",
            "11.0",
            "--app-icon",
            ICON_NAME,
        ])
        .arg("--output-partial-info-plist")
        .arg(&partial)
        .args(["--output-format", "human-readable-text", "--errors"])
        .output();
    let result = match status {
        Ok(out) if out.status.success() && stage.join("Assets.car").is_file() => {
            std::fs::copy(stage.join("Assets.car"), output).map_err(io)?;
            Ok(true)
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let detail = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            println!(
                "跳过 macOS Liquid Glass 图标编译（需要支持 .icon 的 Xcode actool）：{detail}"
            );
            Ok(false)
        }
        Err(err) => {
            println!("跳过 macOS Liquid Glass 图标编译（未找到 xcrun/actool）：{err}");
            Ok(false)
        }
    };
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// 把 [`PROJECT_ICON_SOURCES`] 渲染成项目文件的文档图标，写到 `output`；其余同 [`app_icon`]。
///
/// # Errors
///
/// 同 [`app_icon`]。
fn project_icon(work: &Path, output: &Path) -> Result<(), String> {
    let [large, small] = PROJECT_ICON_SOURCES.map(load_svg);
    let (large, small) = (large?, small?);
    write_icns(work, PROJECT_ICON, output, |pixels| {
        let picture = if pixels <= 40 { &small } else { &large };
        picture.render(pixels, pixels)
    })
}

/// 读取并解析 workspace 根目录下的 SVG 文件 `path`。
fn load_svg(path: &str) -> Result<winc_preview::image::Picture, String> {
    let source = root().join(path);
    let text = std::fs::read_to_string(&source)
        .map_err(|e| format!("读不到 {}：{e}", source.display()))?;
    winc_preview::svg::load(&text, None, None)
}

/// 用 `render` 按 [`ICON_SIZES`] 的各个像素尺寸画出图标，经 `iconutil` 合成 `.icns` 写到
/// `output`；中间文件放在 `work` 下名为 `name` 的 `.iconset` 目录里，完成后删除。
fn write_icns(
    work: &Path,
    name: &str,
    output: &Path,
    render: impl Fn(u32) -> winc_preview::image::Pixels,
) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let iconset = work.join(format!("{name}.iconset"));
    let _ = std::fs::remove_dir_all(&iconset);
    std::fs::create_dir_all(&iconset).map_err(io)?;
    for (size, scale) in ICON_SIZES {
        let name = match scale {
            1 => format!("icon_{size}x{size}.png"),
            _ => format!("icon_{size}x{size}@{scale}x.png"),
        };
        write_png(&iconset.join(name), &render(size * scale))?;
    }

    run(Command::new("iconutil")
        .args(["--convert", "icns", "--output"])
        .arg(output)
        .arg(&iconset))?;
    std::fs::remove_dir_all(&iconset).map_err(io)
}

/// 将应用图标渲染为边长 `size`（像素）的 macOS 图标。
///
/// 整个图标按 [`MACOS_ICON_TILE`] 与 [`ICON_TILE`] 之比缩小后居中放在透明画布上，底板因此位于
/// 模板规定的位置。
pub(crate) fn macos_icon(
    picture: &winc_preview::image::Picture,
    size: u32,
) -> winc_preview::image::Pixels {
    let inner = ((size as f32) * MACOS_ICON_TILE / ICON_TILE).round() as u32;
    let art = picture.render(inner, inner);
    let offset = (size - inner) / 2;
    let row = 4 * size as usize;
    let mut rgba = vec![0; row * size as usize];
    for y in 0..inner as usize {
        let from = &art.rgba[y * 4 * inner as usize..(y + 1) * 4 * inner as usize];
        let at = (y + offset as usize) * row + 4 * offset as usize;
        rgba[at..at + from.len()].copy_from_slice(from);
    }
    winc_preview::image::Pixels {
        width: size,
        height: size,
        rgba,
    }
}

/// 把 RGBA 像素（未预乘）写成 PNG。
fn write_png(path: &Path, pixels: &winc_preview::image::Pixels) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("{}：{e}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), pixels.width, pixels.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&pixels.rgba))
        .map_err(|e| format!("{}：{e}", path.display()))
}

/// 访达「服务」菜单中的服务名，也是 `ServicesMenu.strings` 中各语言译文的键。
const SERVICE_TITLE: &str = "Open in Winc";

/// 写入各语言的服务名（`<语言>.lproj/ServicesMenu.strings`），系统按用户的首选语言显示。
fn write_services_menu(resources: &Path) -> Result<(), String> {
    for (language, title) in [
        ("en", SERVICE_TITLE),
        ("zh-Hans", "在 Winc 中打开"),
        ("zh-Hant", "在 Winc 中開啟"),
    ] {
        let dir = resources.join(format!("{language}.lproj"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}：{e}", dir.display()))?;
        let file = dir.join("ServicesMenu.strings");
        std::fs::write(&file, format!("\"{SERVICE_TITLE}\" = \"{title}\";\n"))
            .map_err(|e| format!("{}：{e}", file.display()))?;
    }
    Ok(())
}

/// 按扩展名声明的文本类型，同 Windows 安装包登记的文本类型（测试核对两处一致）。
const TEXT_EXTENSIONS: &[&str] = &[
    "ada",
    "adb",
    "adoc",
    "ads",
    "asciidoc",
    "asd",
    "ash",
    "asl",
    "asm",
    "astro",
    "atom",
    "awk",
    "axaml",
    "bas",
    "bash",
    "bazel",
    "bb",
    "bib",
    "bzl",
    "c",
    "caddyfile",
    "cc",
    "cfg",
    "cj",
    "cjs",
    "cl",
    "clj",
    "cljc",
    "cljs",
    "cls",
    "cmake",
    "code-workspace",
    "comp",
    "conf",
    "cpp",
    "cppm",
    "cs",
    "csproj",
    "css",
    "csv",
    "csx",
    "cts",
    "cu",
    "cue",
    "cuh",
    "cxx",
    "d",
    "dart",
    "desktop",
    "di",
    "diff",
    "dockerfile",
    "dpk",
    "dpr",
    "dts",
    "dtsi",
    "dtx",
    "edn",
    "el",
    "elm",
    "env",
    "erl",
    "escript",
    "ets",
    "ex",
    "exs",
    "f",
    "f03",
    "f08",
    "f18",
    "f77",
    "f90",
    "f95",
    "fish",
    "for",
    "frag",
    "forge-project",
    "fs",
    "fsi",
    "fsproj",
    "fsx",
    "fx",
    "fxh",
    "g4",
    "gawk",
    "gd",
    "gemspec",
    "geojson",
    "geom",
    "gleam",
    "glsl",
    "go",
    "godot",
    "gql",
    "gradle",
    "graphql",
    "graphqls",
    "groovy",
    "h",
    "haml",
    "handlebars",
    "hbs",
    "hcl",
    "hh",
    "hlsl",
    "hlsli",
    "hpp",
    "hrl",
    "hs",
    "hsc",
    "htm",
    "html",
    "http",
    "hxx",
    "inf",
    "ini",
    "inl",
    "ino",
    "ipp",
    "ipr",
    "ixx",
    "j2",
    "jai",
    "java",
    "jbuilder",
    "jinja",
    "jinja2",
    "jl",
    "jq",
    "js",
    "json",
    "json5",
    "jsonc",
    "jsonl",
    "jsx",
    "just",
    "kdl",
    "kml",
    "ksh",
    "kt",
    "kts",
    "lean",
    "less",
    "liquid",
    "lisp",
    "ll",
    "log",
    "lpr",
    "lsp",
    "ltx",
    "lua",
    "luau",
    "m",
    "mak",
    "markdown",
    "mbt",
    "mbti",
    "md",
    "mdown",
    "mdx",
    "mermaid",
    "mjs",
    "mk",
    "mkd",
    "mkdn",
    "ml",
    "mli",
    "mll",
    "mly",
    "mm",
    "mmd",
    "mts",
    "mustache",
    "nasm",
    "ndjson",
    "nginx",
    "nim",
    "nimble",
    "nims",
    "nix",
    "njk",
    "nomad",
    "nu",
    "nunjucks",
    "nuspec",
    "odin",
    "pas",
    "patch",
    "php",
    "php3",
    "php4",
    "php5",
    "php8",
    "phps",
    "phtml",
    "pl",
    "plg",
    "plist",
    "pm",
    "pod",
    "podspec",
    "pp",
    "prisma",
    "prolog",
    "properties",
    "props",
    "proto",
    "ps1",
    "psd1",
    "psgi",
    "psm1",
    "pxd",
    "py",
    "pyi",
    "pyx",
    "r",
    "rake",
    "rb",
    "rbi",
    "rest",
    "resx",
    "rkt",
    "rockspec",
    "rprofile",
    "rq",
    "rs",
    "rss",
    "rst",
    "s",
    "sass",
    "sbt",
    "sc",
    "scala",
    "scm",
    "scss",
    "service",
    "sh",
    "sld",
    "sol",
    "sparql",
    "sql",
    "ss",
    "star",
    "storyboard",
    "sty",
    "sublime-project",
    "sv",
    "svelte",
    "svg",
    "svh",
    "swift",
    "t",
    "tab",
    "targets",
    "tcl",
    "tesc",
    "tese",
    "tex",
    "textile",
    "tf",
    "tftest",
    "tfvars",
    "thrift",
    "tk",
    "toml",
    "tpp",
    "tres",
    "ts",
    "tscn",
    "tsv",
    "tsx",
    "txt",
    "typ",
    "v",
    "vala",
    "vapi",
    "vb",
    "vbproj",
    "vcxproj",
    "vert",
    "vh",
    "vhd",
    "vhdl",
    "vim",
    "vue",
    "wast",
    "wat",
    "webmanifest",
    "wgsl",
    "wsdl",
    "wxml",
    "wxs",
    "wxss",
    "xaml",
    "xcscheme",
    "xhtml",
    "xib",
    "xml",
    "xsd",
    "xsl",
    "xslt",
    "yaml",
    "yml",
    "zig",
    "zon",
    "zsh",
];

/// Forge 的项目文件（`.forge-project`）的系统类型，由本应用声明（见 [`exported_types`]）。
const PROJECT_TYPE: &str = "com.deeix.winc.project";

/// 生成 `UTExportedTypeDeclarations` 的各项：Forge 的项目文件，遵从 `public.json`。
fn exported_types() -> String {
    format!(
        "\t\t<dict>\n\
         \t\t\t<key>UTTypeIdentifier</key>\n\t\t\t<string>{PROJECT_TYPE}</string>\n\
         \t\t\t<key>UTTypeDescription</key>\n\t\t\t<string>Forge Project</string>\n\
         \t\t\t<key>UTTypeIconFile</key>\n\t\t\t<string>{PROJECT_ICON}</string>\n\
         \t\t\t<key>UTTypeConformsTo</key>\n\t\t\t<array>\n\
         \t\t\t\t<string>public.json</string>\n\t\t\t</array>\n\
         \t\t\t<key>UTTypeTagSpecification</key>\n\t\t\t<dict>\n\
         \t\t\t\t<key>public.filename-extension</key>\n\t\t\t\t<array>\n\
         \t\t\t\t\t<string>forge-project</string>\n\t\t\t\t</array>\n\
         \t\t\t</dict>\n\
         \t\t</dict>\n"
    )
}

/// 生成 `CFBundleDocumentTypes` 的各项，访达的「打开方式」只列出声明了具体类型的应用。
///
/// 文本按系统类型和扩展名各声明一次（系统不认识的扩展名没有类型），另有 Winc 能预览的
/// PDF、EPUB。任意文件（`public.data`）只为能拖到程序坞的图标上。按扩展名的一项等级是
/// `Default`，Winc 的项目文件是 `Owner`，其余是 `Alternate`。
///
/// 文本的系统类型除 `public.text` 外还列出常见的文本子类型，以及不遵从 `public.text` 的属性
/// 列表和日志，使访达的「全部更改」和 `duti` 能把 Winc 设为这些类型的默认打开方式。
fn document_types() -> String {
    let text = [
        "public.plain-text",
        "public.text",
        "public.utf8-plain-text",
        "public.utf16-plain-text",
        "public.source-code",
        "public.script",
        "public.shell-script",
        "public.xml",
        "public.json",
        "public.yaml",
        "public.html",
        "public.css",
        "public.delimited-values-text",
        "net.daringfireball.markdown",
        "com.apple.property-list",
        "public.log",
    ];
    let documents = ["com.adobe.pdf", "org.idpf.epub-container"];
    let types = "LSItemContentTypes";
    [
        document_type("Text Document", "Editor", "Alternate", types, &text),
        document_type(
            "Text Document",
            "Editor",
            "Default",
            "CFBundleTypeExtensions",
            TEXT_EXTENSIONS,
        ),
        document_type("Document", "Viewer", "Alternate", types, &documents),
        document_type("Document", "Editor", "Alternate", types, &["public.data"]),
        document_type("Folder", "Editor", "Alternate", types, &["public.folder"]),
        document_type("Forge Project", "Editor", "Owner", types, &[PROJECT_TYPE]).icon(PROJECT_ICON),
    ]
    .iter()
    .map(DocumentType::plist)
    .collect()
}

/// `CFBundleDocumentTypes` 中的一项：`key` 是 `values` 的写法（系统类型或扩展名），`rank` 是
/// 打开它的优先级，`icon` 是这类文档的图标（`Resources` 中的 `.icns`，不含扩展名）。
struct DocumentType<'a> {
    name: &'a str,
    role: &'a str,
    rank: &'a str,
    key: &'a str,
    values: &'a [&'a str],
    icon: Option<&'a str>,
}

impl<'a> DocumentType<'a> {
    /// 设置这类文档的图标。
    fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 写成 `Info.plist` 中的一项。
    fn plist(&self) -> String {
        let values: String = (self.values.iter())
            .map(|value| format!("\t\t\t\t<string>{value}</string>\n"))
            .collect();
        let icon = self.icon.map_or_else(String::new, |icon| {
            format!("\t\t\t<key>CFBundleTypeIconFile</key>\n\t\t\t<string>{icon}</string>\n")
        });
        let (name, role, rank, key) = (self.name, self.role, self.rank, self.key);
        format!(
            "\t\t<dict>\n\
             \t\t\t<key>CFBundleTypeName</key>\n\t\t\t<string>{name}</string>\n\
             \t\t\t<key>CFBundleTypeRole</key>\n\t\t\t<string>{role}</string>\n\
             {icon}\
             \t\t\t<key>LSHandlerRank</key>\n\t\t\t<string>{rank}</string>\n\
             \t\t\t<key>{key}</key>\n\t\t\t<array>\n{values}\t\t\t</array>\n\
             \t\t</dict>\n"
        )
    }
}

/// 生成一项文档类型，没有单独的图标，参数见 [`DocumentType`]。
fn document_type<'a>(
    name: &'a str,
    role: &'a str,
    rank: &'a str,
    key: &'a str,
    values: &'a [&'a str],
) -> DocumentType<'a> {
    DocumentType {
        name,
        role,
        rank,
        key,
        values,
        icon: None,
    }
}

/// 生成 `Info.plist`；`arch` 是应用的架构（`arm64` 或 `x86_64`），决定请求哪一份 appcast。
///
/// `CFBundleDocumentTypes` 见 [`document_types`]；`CFBundleURLTypes` 声明 `forge://` 链接。
/// `NSServices` 声明一项服务「在 Winc 中打开」（见 [`SERVICE_TITLE`]），只针对文本文件
/// （`public.text`）和文件夹，由应用委托处理，声明了 `NSRequiredContext`，安装后即启用；不安装
/// 扩展，也不修改任何文件类型的默认打开方式。
fn info_plist(
    version: &str,
    updates: &sparkle::UpdateConfig,
    arch: &str,
    has_icon_catalog: bool,
) -> String {
    let icon_name = if has_icon_catalog {
        format!("\n\t<key>CFBundleIconName</key>\n\t<string>{ICON_NAME}</string>")
    } else {
        String::new()
    };
    let updates = updates.plist_entries(arch);
    let types = document_types();
    let exported = exported_types();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDocumentTypes</key>
	<array>
{types}	</array>
	<key>UTExportedTypeDeclarations</key>
	<array>
{exported}	</array>
	<key>CFBundleURLTypes</key>
	<array>
		<dict>
			<key>CFBundleURLName</key>
			<string>{BUNDLE_ID}</string>
			<key>CFBundleURLSchemes</key>
			<array>
				<string>forge</string>
			</array>
		</dict>
	</array>
	<key>NSServices</key>
	<array>
		<dict>
			<key>NSMenuItem</key>
			<dict>
				<key>default</key>
				<string>{SERVICE_TITLE}</string>
			</dict>
			<key>NSMessage</key>
			<string>openInWinc</string>
			<key>NSRequiredContext</key>
			<dict/>
			<key>NSSendFileTypes</key>
			<array>
				<string>public.text</string>
				<string>public.folder</string>
			</array>
		</dict>
	</array>
	<key>CFBundleAllowMixedLocalizations</key>
	<false/>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleLocalizations</key>
	<array>
		<string>en</string>
		<string>zh-Hans</string>
		<string>zh-Hant</string>
	</array>
	<key>CFBundleDisplayName</key>
	<string>{APP_NAME}</string>
	<key>CFBundleExecutable</key>
	<string>winc</string>
	<key>CFBundleIconFile</key>
	<string>{ICON_NAME}</string>{icon_name}
	<key>CFBundleIdentifier</key>
	<string>{BUNDLE_ID}</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>{APP_NAME}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>CFBundleVersion</key>
	<string>{version}</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.developer-tools</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
	<key>NSSupportsAutomaticGraphicsSwitching</key>
	<true/>
{updates}</dict>
</plist>
"#
    )
}
