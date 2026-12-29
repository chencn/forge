//! 新建代码插件的文件：清单、语言文件、介绍和主进程脚本。
//!
//! 主进程是只依赖 Python 3 标准库的脚本，页面、插件栏按钮、一个字符串选项和一个键盘动作
//! 的名称与标题都写在语言文件中，清单以 `%键%` 引用。

use winc_config::Json;
use winc_config::plugin::authoring::{MANIFEST_FILE, SCHEMA_URL};

use super::CHANGELOG;

/// 生成的文件所在的子目录，相对插件目录。
pub(super) const FOLDERS: [&str; 1] = ["locales"];

/// 新代码插件的全部文件：相对插件目录的路径与内容。
pub(super) fn files(id: &str, name: &str) -> Vec<(&'static str, String)> {
    let quoted = Json::String(name.to_owned()).compact();
    let locale = |description: &str, setting: &str, hint: &str, page: &str, button: &str| {
        format!(
            r#"{{
  "plugin.name": {quoted},
  "plugin.description": "{description}",
  "setting.greeting.title": "{setting}",
  "setting.greeting.description": "{hint}",
  "page.hello.title": "{page}",
  "button.hello.title": "{button}"
}}
"#
        )
    };
    vec![
        (MANIFEST_FILE, manifest(id)),
        (
            "locales/en-US.json",
            locale(
                "A code plugin with its own page, written in Python.",
                "Greeting",
                "Text shown at the top of the page.",
                "Hello",
                "Open the Hello page",
            ),
        ),
        (
            "locales/zh-CN.json",
            locale(
                "带有独立页面、用 Python 编写的代码插件。",
                "问候语",
                "显示在页面顶部的文字。",
                "你好",
                "打开你好页面",
            ),
        ),
        ("main.py", MAIN.to_owned()),
        ("OVERVIEW.md", overview(name)),
        ("CHANGELOG.md", CHANGELOG.to_owned()),
    ]
}

/// 新插件的介绍，以名称 `name` 为标题。
fn overview(name: &str) -> String {
    format!(
        "# {name}\n\n\
         A code plugin with its own page. The page is drawn by Winc from a list of nodes that \
         `main.py` sends, and a button on the tab bar opens it.\n\n\
         ## Requirements\n\n\
         - Python 3 on the `PATH`\n\n\
         ## Packaging\n\n\
         Use `${{plugin:dir}}/main.py` as the script path, even with interpreter options. \
         List additional files in \
         `main.files`, for example `\"files\": [\"helper.py\", \"data/labels.json\"]`. \
         Directories are not packed recursively.\n\n\
         ## Platforms\n\n\
         macOS, Linux and Windows\n"
    )
}

/// 新插件的清单。`id` 已通过 [`winc_config::plugin::valid_id`]，无需转义。
fn manifest(id: &str) -> String {
    let version = winc_version::VERSION;
    format!(
        r#"{{
  "$schema": "{SCHEMA_URL}",
  "manifestVersion": 1,
  "type": "code",
  "id": "{id}",
  "name": "%plugin.name%",
  "description": "%plugin.description%",
  "version": "0.1.0",
  "winc": ">={version}",
  "permissions": [{{ "kind": "process", "command": "python3" }}],
  "main": {{ "command": "python3 ${{plugin:dir}}/main.py" }},
  "contributes": {{
    "settings": [
      {{
        "key": "greeting",
        "title": "%setting.greeting.title%",
        "description": "%setting.greeting.description%",
        "type": "string",
        "default": "Hello from a code plugin"
      }}
    ],
    "pages": [{{ "id": "hello", "title": "%page.hello.title%" }}],
    "buttons": [
      {{
        "command": "page:{id}.hello",
        "where": "tabBar",
        "title": "%button.hello.title%",
        "icon": "winc:layers"
      }}
    ],
    "keybindings": [
      {{ "key": "ctrl+alt+h", "command": "main:{id}.wave" }}
    ]
  }}
}}
"#
    )
}

/// 主进程脚本。
const MAIN: &str = r##""""Main process of a Winc code plugin.

Winc starts this script and exchanges JSON messages with it over stdin and stdout.
"""
import json
import sys

# The plugin settings, a click counter, and the pages that are currently open.
state = {"settings": {}, "count": 0, "open": set()}


def read_message():
    """Read one message: headers, a blank line, then a JSON body of Content-Length bytes."""
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        name, _, value = line.partition(b":")
        if name.lower() == b"content-length":
            length = int(value)
    if length is None:
        return None
    return json.loads(sys.stdin.buffer.read(length))


def send(method, params):
    """Send one message to Winc with the same framing."""
    body = json.dumps({"jsonrpc": "2.0", "method": method, "params": params}).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def render(page):
    """Draw a page. Every render replaces the whole page with the nodes listed here."""
    greeting = state["settings"].get("greeting", "Hello")
    nodes = [
        {"type": "heading", "text": greeting},
        {"type": "text", "text": "This page is drawn by Winc from the nodes below."},
        {"type": "separator"},
        {"type": "text", "text": f"The button was clicked {state['count']} times."},
        {"type": "button", "id": "count", "text": "Count", "primary": True},
        {"type": "button", "id": "reset", "text": "Reset"},
        {"type": "code", "language": "python", "text": "send('winc/render', {'page': page, 'nodes': nodes})"},
        {"type": "link", "text": "Plugin documentation", "url": "https://github.com/DEEIX-AI/winc-plugins"},
        # Add more nodes here. Types: heading, text (optional "muted": true), code, link (with
        # "url" or "id"), list, progress, separator, button, input, markdown (with "source"),
        # math (with "latex"), table (with "head" and "body"), box (with "children") and tabs
        # (with "titles" and "children").
    ]
    send("winc/render", {"page": page, "nodes": nodes})


def main():
    while True:
        message = read_message()
        if message is None:
            return
        method, params = message.get("method"), message.get("params") or {}
        if method in ("winc/initialize", "winc/settingsChanged"):
            state["settings"] = params.get("settings", {})
            for page in state["open"]:
                render(page)
        elif method == "winc/pageOpened":
            state["open"].add(params["page"])
            render(params["page"])
        elif method == "winc/pageClosed":
            state["open"].discard(params["page"])
        elif method == "winc/click":
            # The button id is the one given in the node.
            state["count"] = 0 if params.get("id") == "reset" else state["count"] + 1
            render(params["page"])
        elif method == "winc/action" and params.get("action") == "wave":
            # Runs the keybinding declared as main:<plugin id>.wave in plugin.json.
            send("winc/notify", {"message": state["settings"].get("greeting", "Hello")})
        elif method == "winc/exit":
            return


main()
"##;
