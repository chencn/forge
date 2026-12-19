//! `sparkle` 模块的测试：`键=值` 文本的解析、环境变量优先，以及 `Info.plist` 中的更新键。

use super::*;

const TEXT: &str = r#"
# 注释
WINC_UPDATE_CHANNELS="global=https://dl.example.com/winc/ cn=https://dl.example.cn/winc"
WINC_UPDATE_PUBLIC_KEY="abc+/="
"#;

// `TEXT` 中的地址前缀以 `/` 结尾，解析后必须去掉；两个通道的顺序保持不变。
#[test]
fn channels_and_key_come_from_the_file_unless_the_environment_sets_them() {
    let config = UpdateConfig::parse(TEXT, |_| None);
    assert_eq!(
        config.channels,
        [
            (
                "global".to_owned(),
                "https://dl.example.com/winc".to_owned()
            ),
            ("cn".to_owned(), "https://dl.example.cn/winc".to_owned()),
        ]
    );
    assert_eq!(config.public_key, "abc+/=");
    assert!(config.enabled());

    let env =
        |key: &str| (key == "WINC_UPDATE_CHANNELS").then(|| "a=http://127.0.0.1:1".to_owned());
    // 环境变量只提供通道，公钥仍然取自文本。
    let config = UpdateConfig::parse(TEXT, env);
    assert_eq!(
        config.channels,
        [("a".to_owned(), "http://127.0.0.1:1".to_owned())]
    );
    assert_eq!(config.public_key, "abc+/=");
}
