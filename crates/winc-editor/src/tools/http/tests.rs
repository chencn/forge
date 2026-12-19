//! `.http` 请求文件的测试：拆分请求、请求头与正文、变量替换，以及 `curl` 输出的解析。

use super::*;

/// 样本：开头的变量定义、两个请求（第二个带续写的查询参数、请求头和 JSON 正文），以及一段
/// 只有注释的内容。
const SAMPLE: &str = "@host = https://api.example.com
@token = abc

### 列出用户
GET {{host}}/users HTTP/1.1
Accept: application/json

###
# 新建用户
POST {{host}}/users
    ?notify=1
    &dry=0
Authorization: Bearer {{token}}
Content-Type: application/json

{\"name\": \"{{missing}}\"}


### 只有注释
# 没有请求
";

#[test]
fn a_request_has_its_headers_body_and_variables_filled_in() {
    let text = Rope::from_str(SAMPLE);
    let get = request_at(&text, 5).unwrap();
    assert_eq!(get.line, 4);
    assert_eq!(
        (get.method.as_str(), get.url.as_str()),
        ("GET", "https://api.example.com/users")
    );
    assert_eq!(get.headers, [("Accept".into(), "application/json".into())]);
    assert!(get.body.is_empty());

    // 光标在正文中也属于这个请求；没有定义的变量保留原样，正文末尾的空行去掉。
    let post = request_at(&text, 16).unwrap();
    assert_eq!(post.url, "https://api.example.com/users?notify=1&dry=0");
    assert_eq!(
        post.headers[0],
        ("Authorization".into(), "Bearer abc".into())
    );
    assert_eq!(post.body, "{\"name\": \"{{missing}}\"}");

    // 分隔行之后只有注释的一段没有请求；只写网址的一行是 GET。
    assert_eq!(request_at(&text, 21), None);
    let bare = request_at(&Rope::from_str("https://example.com\n"), 0).unwrap();
    assert_eq!(bare.method, "GET");
}
