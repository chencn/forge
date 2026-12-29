//! 通过真实子进程管道测试语言服务器的应用集成。

use std::time::{Duration, Instant};

use winc_i18n::t;

use crate::app::lsp::ServerKey;

use super::*;

mod diagnostics;
mod interactive;
mod plugin;
mod remote;
mod rename;
mod snippet;
mod windows;

/// 等待协议事件的测试时限（5 秒）。
///
/// 容纳首次启动和管道调度，服务器无响应时不会挂起测试。
const TIMEOUT: Duration = Duration::from_secs(5);

/// 固定应答初始化、打开文档和关闭请求的测试服务器。
///
/// 代码操作依次为来源、重构（不可用）和快速修复三类，菜单按类别分组后快速修复在前。
/// 逐条记录收到的消息及进程号，供测试核对同步顺序；每条经 `dd` 合并后一次写入，多个服务器
/// 共用记录文件时各条不会交错。第三个参数为 `every` 时为每个打开的文档
/// 发布诊断，否则只为第一个参数的 URI 发布；为 `quiet` 时悬停没有结果，补全只有一个候选；
/// 为 `inlay` 时另外提供内联提示：第 0 行 `()` 之后的返回类型，带说明和写进代码的修改。为 `pull`
/// 时不发布诊断，改为声明拉取诊断：首次请求返回结果 `r1`，带上 `r1` 的请求返回未变。保存后
/// 要求客户端刷新诊断，此后的请求返回新的结果 `r2`。文档路径含 `lsp-modified-nav` 时，第一个
/// 定义或引用请求以 `ContentModified` 拒绝；含 `lsp-stuck-nav` 时每个都拒绝。
/// 第四个参数可指定定义所在的文件；第五个参数为 `list` 时另外返回当前文件中的一处位置。
const SERVER: &str = r#"#!/bin/sh
export LC_ALL=C
uri=$1
trace=$2
fail=$3
send() {
    printf 'Content-Length: %s\r\n\r\n%s' "${#1}" "$1"
}
diagnose() {
    send "{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{\"uri\":\"$1\",\"version\":1,\"diagnostics\":[{\"range\":{\"start\":{\"line\":0,\"character\":3},\"end\":{\"line\":0,\"character\":6}},\"severity\":1,\"message\":\"Unexpected token\",\"source\":\"fake\",\"code\":\"E0001\"},{\"range\":{\"start\":{\"line\":1,\"character\":4},\"end\":{\"line\":1,\"character\":9}},\"severity\":2,\"message\":\"Unused value\"}]}}"
}
reply() {
    id=${body#*'"id":'}
    id=${id%%,*}
    send "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":$1}"
}
reject() {
    id=${body#*'"id":'}
    id=${id%%,*}
    send "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32801,\"message\":\"content modified\"}}"
}
while IFS=' ' read -r header length && IFS= read -r blank; do
    body=$(/bin/dd bs=1 count="${length%?}" 2>/dev/null)
    printf '{"testPid":"%s",%s\n' "$$" "${body#\{}" | /bin/dd obs=1048576 2>/dev/null >> "$trace"
    case "$body" in
        *'"method":"initialize"'*)
            if [ "$fail" = fail ]; then
                echo 'test server failure' >&2
                exit 1
            fi
            common='"positionEncoding":"utf-16","definitionProvider":true,"referencesProvider":true'
            sync='"textDocumentSync":{"openClose":true,"change":2,"save":{"includeText":true}}'
            [ "$fail" = nosync ] && sync='"textDocumentSync":{"openClose":true,"change":0,"save":true}'
            edits='"documentFormattingProvider":true,"documentRangeFormattingProvider":true,"renameProvider":{"prepareProvider":true}'
            fix='"codeActionProvider":{"resolveProvider":true},"executeCommandProvider":{"commands":["sample.fix"]}'
            case "$uri" in
                *lsp-fixall*) fix='"codeActionProvider":{"resolveProvider":true,"codeActionKinds":["quickfix","source.fixAll.fake"]},"executeCommandProvider":{"commands":["sample.fix"]}' ;;
            esac
            cards='"hoverProvider":true,"documentHighlightProvider":true,"completionProvider":{"resolveProvider":true,"triggerCharacters":["."]},"signatureHelpProvider":{"triggerCharacters":["(",","]}'
            symbols='"workspaceSymbolProvider":true,"documentSymbolProvider":true,"semanticTokensProvider":{"legend":{"tokenTypes":["parameter","function"],"tokenModifiers":[]},"full":{"delta":true},"range":true}'
            inlays=''
            [ "$fail" = inlay ] && inlays=',"inlayHintProvider":{"resolveProvider":true}'
            [ "$fail" = pull ] && inlays=',"diagnosticProvider":{"identifier":"fake","interFileDependencies":false,"workspaceDiagnostics":false}'
            send "{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"capabilities\":{$common,$sync,$edits,$fix,$cards,$symbols$inlays}}}"
            ;;
        *'"method":"textDocument/didOpen"'*)
            opened=${body#*'"uri":"'}
            opened=${opened%%'"'*}
            case "$body" in
                *"$uri"*) [ "$fail" = pull ] || [ "$fail" = nosync ] || diagnose "$uri" ;;
                *) if [ "$fail" = every ]; then diagnose "$opened"; fi ;;
            esac
            send '{"jsonrpc":"2.0","method":"$/progress","params":{"token":"index","value":{"kind":"begin","title":"Indexing","percentage":45}}}'
            ;;
        *'"method":"textDocument/didChange"'*)
            send '{"jsonrpc":"2.0","method":"$/progress","params":{"token":"fetch","value":{"kind":"begin","title":"Fetching"}}}'
            ;;
        *'"method":"textDocument/didSave"'*)
            send '{"jsonrpc":"2.0","method":"$/progress","params":{"token":"index","value":{"kind":"end"}}}'
            if [ "$fail" = pull ]; then
                saved=1
                send '{"jsonrpc":"2.0","id":"refresh-1","method":"workspace/diagnostic/refresh"}'
            elif [ "$fail" = nosync ]; then
                send "{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/publishDiagnostics\",\"params\":{\"uri\":\"$uri\",\"version\":7,\"diagnostics\":[{\"range\":{\"start\":{\"line\":0,\"character\":3},\"end\":{\"line\":0,\"character\":7}},\"severity\":1,\"message\":\"Saved problem\"}]}}"
            fi
            ;;
        *'"method":"textDocument/diagnostic"'*)
            problem='{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"severity":1,"message":'
            case "$saved:$body" in
                1:*) reply "{\"kind\":\"full\",\"resultId\":\"r2\",\"items\":[$problem\"Pulled again\"}]}" ;;
                *'"previousResultId":"r1"'*) reply '{"kind":"unchanged","resultId":"r1"}' ;;
                *) reply "{\"kind\":\"full\",\"resultId\":\"r1\",\"items\":[$problem\"Pulled problem\"}]}" ;;
            esac
            ;;
        *'"method":"textDocument/definition"'*|*'"method":"textDocument/references"'*)
            target="{\"uri\":\"${4:-$uri}\",\"range\":{\"start\":{\"line\":0,\"character\":3},\"end\":{\"line\":0,\"character\":7}}}"
            if [ -n "$4" ] && [ "$5" != list ]; then reply "$target"; continue; fi
            second="{\"uri\":\"$uri\",\"range\":{\"start\":{\"line\":1,\"character\":4},\"end\":{\"line\":1,\"character\":11}}}"
            whole='{"start":{"line":0,"character":0},"end":{"line":3,"character":0}}'
            case "$uri" in
                *lsp-modified-nav*) if [ -z "$modified" ]; then modified=1; reject; continue; fi ;;
                *lsp-stuck-nav*) reject; continue ;;
            esac
            other="{\"uri\":\"${uri%/*}/a.txt\",\"range\":{\"start\":{\"line\":1,\"character\":4},\"end\":{\"line\":1,\"character\":11}}}"
            case "$uri:$body" in
                *lsp-empty-nav*) reply '[]' ;;
                *lsp-whole-nav*) reply "[{\"targetUri\":\"$uri\",\"targetRange\":$whole,\"targetSelectionRange\":$whole}]" ;;
                *lsp-self-nav*'"textDocument/definition"'*) reply "[$target]" ;;
                *lsp-self-nav*) reply "[$other,$second]" ;;
                *) reply "[$target,$target,$second]" ;;
            esac
            ;;
        *'"method":"textDocument/hover"'*)
            [ "$fail" = quiet ] && { reply null; continue; }
            reply '{"contents":{"kind":"markdown","value":"```rust\nfn main()\n```\n\n---\n\n**Application entry point** for `main`."}}'
            ;;
        *'"method":"textDocument/completion"'*)
            [ "$fail" = quiet ] && { reply '{"isIncomplete":false,"items":[{"label":"maintain","kind":3}]}'; continue; }
            reply '{"isIncomplete":false,"items":[{"label":"mainland","kind":3,"detail":"fn mainland(route: &Route) -> Option<Port>","textEdit":{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"newText":"mainland"}},{"label":"main_other","kind":6,"labelDetails":{"description":"Option<String>"}}]}'
            ;;
        *'"method":"completionItem/resolve"'*)
            reply '{"label":"mainland","documentation":{"kind":"markdown","value":"Finds the **mainland** port on `route`.\n\nReturns `None` when the route stays offshore."},"additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"// imported\n"}]}'
            ;;
        *'"method":"textDocument/documentHighlight"'*)
            highlight() {
                printf '{"range":{"start":{"line":%s,"character":%s},"end":{"line":%s,"character":%s}},"kind":%s}' "$1" "$2" "$1" "$3" "$4"
            }
            reply "[$(highlight 0 3 7 3),$(highlight 2 4 8 2),$(highlight 3 16 20 2)]"
            ;;
        *'"method":"textDocument/signatureHelp"'*)
            reply '{"signatures":[{"label":"main(value: i32, name: &str)","parameters":[{"label":[5,15],"documentation":"Value to display"},{"label":"name: &str"}]}],"activeParameter":0}'
            ;;
        *'"method":"textDocument/formatting"'*|*'"method":"textDocument/rangeFormatting"'*)
            reply '[{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"newText":"pretty_main"}]'
            ;;
        *'"method":"textDocument/prepareRename"'*)
            reply '{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"placeholder":"main"}'
            ;;
        *'"method":"textDocument/rename"'*)
            other=${uri%/*}/a.txt
            edit='[{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"newText":"renamed"}]'
            reply "{\"changes\":{\"$uri\":$edit,\"$other\":$edit}}"
            ;;
        *'"method":"textDocument/codeAction"'*)
            case "$body" in
                *'"only":["source.fixAll"]'*)
                    unrelated="{\"title\":\"Unrelated\",\"edit\":{\"changes\":{\"$uri\":[{\"range\":{\"start\":{\"line\":1,\"character\":4},\"end\":{\"line\":1,\"character\":11}},\"newText\":\"dbg\"}]}}}"
                    reply "[$unrelated,{\"title\":\"Fix all issues\",\"kind\":\"source.fixAll.fake\",\"edit\":null,\"data\":2}]"
                    continue
                    ;;
            esac
            organize='{"title":"Organize declarations","kind":"source.organizeImports","command":{"command":"sample.fix","title":"Organize declarations"}}'
            extract='{"title":"Extract into function","kind":"refactor.extract","disabled":{"reason":"Select a complete expression"}}'
            replace='{"title":"Replace name with a preferred form","kind":"quickfix","isPreferred":true,"data":1}'
            reply "[$organize,$extract,$replace]"
            ;;
        *'"method":"codeAction/resolve"'*)
            case "$body" in
                *'"data":2'*)
                    case "$uri" in
                        *disabled.rs*)
                            reply "{\"title\":\"Fix all issues\",\"kind\":\"source.fixAll.fake\",\"disabled\":{\"reason\":\"No applicable fixes\"},\"edit\":{\"changes\":{\"$uri\":[{\"range\":{\"start\":{\"line\":1,\"character\":4},\"end\":{\"line\":1,\"character\":11}},\"newText\":\"eprint\"}]}}}"
                            ;;
                        *)
                            reply "{\"title\":\"Fix all issues\",\"kind\":\"source.fixAll.fake\",\"edit\":{\"changes\":{\"$uri\":[{\"range\":{\"start\":{\"line\":1,\"character\":4},\"end\":{\"line\":1,\"character\":11}},\"newText\":\"eprint\"}]}}}"
                            ;;
                    esac
                    continue
                    ;;
            esac
            reply '{"title":"Replace name with a preferred form","command":{"command":"sample.fix","title":"Replace name with a preferred form"}}'
            ;;
        *'"method":"workspace/executeCommand"'*)
            reply null
            case "$uri" in
                *lsp-stale-edit*) sleep 0.5 ;;
            esac
            edit='[{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"newText":"fixed"}]'
            if [ "$fail" = nosync ]; then
                send "{\"jsonrpc\":\"2.0\",\"id\":\"apply-1\",\"method\":\"workspace/applyEdit\",\"params\":{\"edit\":{\"documentChanges\":[{\"textDocument\":{\"uri\":\"$uri\",\"version\":7},\"edits\":$edit}]}}}"
            else
                send "{\"jsonrpc\":\"2.0\",\"id\":\"apply-1\",\"method\":\"workspace/applyEdit\",\"params\":{\"edit\":{\"changes\":{\"$uri\":$edit}}}}"
            fi
            ;;
        *'"method":"workspace/symbol"'*)
            reply "[{\"name\":\"main\",\"kind\":12,\"location\":{\"uri\":\"$uri\",\"range\":{\"start\":{\"line\":0,\"character\":3},\"end\":{\"line\":0,\"character\":7}}}}]"
            ;;
        *'"method":"textDocument/documentSymbol"'*)
            reply '[{"name":"Server symbol","kind":12,"range":{"start":{"line":0,"character":0},"end":{"line":2,"character":1}},"selectionRange":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}}}]'
            ;;
        *'"method":"textDocument/semanticTokens/range"'*)
            reply '{"data":[0,3,4,0,0]}'
            ;;
        *'"method":"textDocument/semanticTokens/full/delta"'*)
            reply '{"resultId":"2","edits":[{"start":3,"deleteCount":1,"data":[1]}]}'
            ;;
        *'"method":"textDocument/semanticTokens/full"'*)
            reply '{"resultId":"1","data":[0,3,4,0,0]}'
            ;;
        *'"method":"textDocument/inlayHint"'*)
            at='{"line":0,"character":9}'
            reply "[{\"position\":$at,\"label\":\" -> ()\",\"kind\":1,\"textEdits\":[{\"range\":{\"start\":$at,\"end\":$at},\"newText\":\" -> ()\"}],\"data\":1}]"
            ;;
        *'"method":"inlayHint/resolve"'*)
            at='{"line":0,"character":9}'
            reply "{\"position\":$at,\"label\":\" -> ()\",\"kind\":1,\"tooltip\":\"Return type\"}"
            ;;
        *'"method":"shutdown"'*) send '{"jsonrpc":"2.0","id":1,"result":null}' ;;
        *'"method":"exit"'*) exit 0 ;;
    esac
done
"#;

/// 提供带固定路径和配置的 Rust 文档及测试进程命令。
fn server_app(name: &str, fail: bool) -> (App, PathBuf, ServerKey, PathBuf) {
    let dir = sample_folder(name);
    let file = dir.join("short.rs");
    let script = dir.join("fake-ls");
    let trace = dir.join("messages.jsonl");
    let mode = if fail { "fail" } else { "ok" };
    let uri = winc_lsp::file_uri(&file).unwrap();
    winc_backend::testing::write_script(&script, SERVER);
    let mut app = app_with(&file, false);
    app.config.lsp_enabled = Some(true);
    app.config.lsp_commands.insert(
        "rust".into(),
        vec![
            format!(
                "\"{}\" \"{uri}\" \"{}\" {mode}",
                script.display(),
                trace.display(),
            )
            .into(),
        ],
    );
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    let key = ServerKey {
        root: dir.clone(),
        program: script,
        args: vec![uri.into(), trace.clone().into_os_string(), mode.into()],
        options: None,
        user_options: None,
        overrides: Vec::new(),
        plugin_env: false,
        project: None,
        env: Vec::new(),
    };
    (app, dir, key, trace)
}

#[test]
fn a_failure_notice_does_not_restart_a_recovered_server() {
    use crate::app::{NoticeAction, input::context_menu::MenuCommand};

    let (mut app, dir, key, trace) = server_app("lsp-old-failure-notice", true);
    app.run_top_notice_action();
    let failure = |card: &crate::app::Notice| {
        card.live()
            && matches!(&card.action, Some(NoticeAction::LspFailure { key: failed, .. }) if *failed == key)
    };
    wait_for(&mut app, |app| app.notices.cards().iter().any(&failure));
    let notice = app
        .notices
        .cards()
        .iter()
        .find(|card| failure(card))
        .unwrap()
        .id;
    winc_backend::testing::write_script(&key.program, &SERVER.replace("= fail ]", "= never ]"));
    let id = app.editor.active().unwrap().id;
    app.run_lsp_command(MenuCommand::LspRestart, id);
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().lsp_diagnostics(0..2).count() == 2
    });
    assert_eq!(starts(&trace), 2);

    app.secondary_notice_action(notice);
    assert!(app.editor.active().unwrap().lsp_attached());
    assert_eq!(starts(&trace), 2);
    assert!(!methods(&trace).iter().any(|method| method == "shutdown"));
    finish_server_fixture(app, dir);
}

/// 轮询应用接收的协议事件，直到断言条件满足。
///
/// 超时时报告状态项及其悬停提示，提示中含启动失败的原因。
fn wait_for(app: &mut App, mut done: impl FnMut(&App) -> bool) {
    let until = Instant::now() + TIMEOUT;
    loop {
        app.poll_lsp(None);
        if done(app) {
            return;
        }
        assert!(
            Instant::now() < until,
            "{:?} {:?}",
            app.lsp_status(),
            app.lsp_status_tip()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 从服务器的访问记录中返回已收到的协议方法。
fn methods(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let json = winc_config::Json::parse(line)?;
            Some(json.get("method")?.as_str()?.to_owned())
        })
        .collect()
}

/// 返回测试服务器进程的启动次数。
fn starts(trace: &Path) -> usize {
    methods(trace).iter().filter(|m| *m == "initialize").count()
}

/// 最新的 `root` 服务器是否收到了 `file` 的打开通知，且尚未关闭它。
fn opened_on(trace: &Path, root: &Path, file: &Path) -> bool {
    let Ok(frames) = std::fs::read_to_string(trace) else {
        return false;
    };
    let root = winc_lsp::file_uri(root).unwrap();
    let uri = winc_lsp::file_uri(file).unwrap();
    let mut server = None;
    let mut open = false;
    for frame in frames.lines().filter_map(winc_config::Json::parse) {
        let Some(pid) = frame
            .get("testPid")
            .and_then(winc_config::Json::as_str)
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        let method = frame.get("method").and_then(winc_config::Json::as_str);
        let params = frame.get("params");
        if method == Some("initialize")
            && params
                .and_then(|params| params.get("rootUri"))
                .and_then(winc_config::Json::as_str)
                == Some(root.as_str())
        {
            server = Some(pid);
            open = false;
        } else if server == Some(pid) {
            if method == Some("shutdown") {
                open = false;
            } else if params
                .and_then(|params| params.get("textDocument"))
                .and_then(|doc| doc.get("uri"))
                .and_then(winc_config::Json::as_str)
                == Some(uri.as_str())
            {
                match method {
                    Some("textDocument/didOpen") => open = true,
                    Some("textDocument/didClose") => open = false,
                    _ => {}
                }
            }
        }
    }
    open
}

/// 是否正在显示 `key` 的启用提示。
fn offers(app: &App, key: &ServerKey) -> bool {
    let action = Some(crate::app::NoticeAction::EnableLsp(key.clone()));
    (app.notices.cards().iter()).any(|notice| notice.live() && notice.action == action)
}

/// 模拟重新运行：清除本次运行已询问的记录、显示中的提示和查找结果，保留持久化的选择。
fn next_run(app: &mut App) {
    app.link.shared.lsp_asked.borrow_mut().clear();
    app.notices.clear();
    app.forget_lsp_probes();
}

/// 验证用户为项目启用过的服务器此后直接启动，不再询问，与「启动所有项目的语言服务器」无关；
/// 参数不同即为另一个服务器，原有的启用记录不适用。
#[test]
fn lsp_approved_servers_start_without_asking() {
    let (mut app, dir, key, trace) = server_app("lsp-approved", false);
    assert!(!app.switch_on(Setting::LspAutoStart));
    assert!(offers(&app, &key));
    assert_eq!(starts(&trace), 0);
    app.run_top_notice_action();
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().lsp_diagnostics(0..2).count() == 2
    });
    assert_eq!(app.state.lsp.approved.len(), 1);
    app.stop_all_lsp();
    wait_for(&mut app, |app| !app.lsp_running());

    next_run(&mut app);
    // 将已批准的字符串命令改写为带参数的对象。
    use winc_config::Json;
    let args = key
        .args
        .iter()
        .map(|s| Json::String(s.to_str().unwrap().into()));
    let object = Json::object([
        (
            "command",
            Json::String(key.program.to_str().unwrap().into()),
        ),
        ("args", Json::Array(args.collect())),
    ]);
    let text = format!(
        r#"{{"lsp":{{"commands":{{"rust":{}}}}}}}"#,
        object.compact()
    );
    app.config.lsp_commands = winc_config::Config::parse(&text).0.lsp_commands;
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    assert!(!offers(&app, &key));
    wait_for(&mut app, |_| starts(&trace) == 2);
    app.stop_all_lsp();
    wait_for(&mut app, |app| !app.lsp_running());

    // 同一项目中新打开的文件同样直接启动。
    let other = dir.join("second.rs");
    std::fs::write(&other, "fn other() {}\n").unwrap();
    app.open_path(&other);
    let second = app.editor.active().unwrap().id;
    app.probe_lsp(second, false);
    assert!(app.notices.is_empty());
    wait_for(&mut app, |_| starts(&trace) == 3);
    app.stop_all_lsp();
    wait_for(&mut app, |app| !app.lsp_running());

    let command = &app.config.lsp_commands["rust"][0];
    let command = format!("{} changed", command.line.strip_suffix(" ok").unwrap());
    app.config
        .lsp_commands
        .insert("rust".into(), vec![command.into()]);
    app.probe_lsp(second, false);
    let changed = matches!(
        &app.notices.top().unwrap().action,
        Some(crate::app::NoticeAction::EnableLsp(key)) if key.args.last().unwrap() == "changed"
    );
    assert!(changed);
    assert!(!app.lsp_running());
    assert_eq!(starts(&trace), 3);
    std::fs::remove_dir_all(dir).unwrap();
}

/// 提供含两条服务器命令的项目，以及定义指向的外部项目。
fn external_definition_app(name: &str) -> (App, PathBuf, PathBuf, PathBuf, PathBuf) {
    let (mut app, source, _, trace) = server_app(name, false);
    let project = sample_folder(&format!("{name}-project"));
    let uri = winc_lsp::file_uri(&project.join("short.rs")).unwrap();
    let other_trace = source.join("other-messages.jsonl");
    let commands = app.config.lsp_commands.get_mut("rust").unwrap();
    let other = (commands[0].line).replace(trace.to_str().unwrap(), other_trace.to_str().unwrap());
    commands[0].line.push_str(&format!(" \"{uri}\""));
    commands.push(other.into());
    app.config.lsp_auto_start = Some(true);
    next_run(&mut app);
    let source_id = app.editor.active().unwrap().id;
    app.probe_lsp(source_id, false);
    let file = source.join("short.rs");
    wait_for(&mut app, |_| {
        opened_on(&trace, &source, &file) && opened_on(&other_trace, &source, &file)
    });
    (app, source, project, trace, other_trace)
}

/// 依赖随来源重启；配置更新取消旧的重启，直到目标项目被明确选用。
#[test]
fn external_definition_uses_only_its_source_until_the_project_is_started() {
    use crate::app::input::context_menu::MenuCommand;

    let (mut app, source, project, trace, other_trace) =
        external_definition_app("lsp-definition-source");
    let path = project.join("short.rs");
    let original = source.join("short.rs");

    app.jump_to(0, 3, 0);
    app.go_to_definition();
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().path.as_ref() == Some(&path)
            && opened_on(&trace, &source, &path)
    });
    let id = app.editor.active().unwrap().id;
    app.run_lsp_command(MenuCommand::LspRestart, id);
    wait_for(&mut app, |_| {
        starts(&trace) == 2 && opened_on(&trace, &source, &path)
    });

    app.run_lsp_command(MenuCommand::LspRestart, id);
    let mut config = app.config.clone();
    config.lsp_auto_start = Some(false);
    config
        .lsp_servers
        .entry("fake-ls".into())
        .or_default()
        .env
        .insert("FAKE_LEVEL".into(), "2".into());
    app.adopt_config(config.clone());
    wait_for(&mut app, |app| !app.lsp_running());
    assert_eq!((starts(&trace), starts(&other_trace)), (2, 1));

    config.lsp_auto_start = Some(true);
    app.adopt_config(config);
    app.auto_start_lsp();
    wait_for(&mut app, |_| {
        opened_on(&trace, &source, &original) && opened_on(&other_trace, &source, &original)
    });
    assert!(!app.editor.document(id).unwrap().lsp_attached());
    assert_eq!((starts(&trace), starts(&other_trace)), (3, 2));
    assert!(app.notices.is_empty());

    // 在同一项目的另一标签明确启动，依赖标签随项目恢复，而不再复用旧来源。
    app.config.lsp_auto_start = Some(false);
    app.open_path(&project.join("src/main.rs"));
    let sibling = app.editor.active().unwrap().id;
    // 查找重新进行时，当前标签可能只有导航记录，还没有可用的查找结果。
    app.forget_lsp_probes();
    app.run_lsp_command(MenuCommand::LspStart, sibling);
    wait_for(&mut app, |_| {
        opened_on(&trace, &project, &path) && opened_on(&other_trace, &project, &path)
    });
    assert_eq!((starts(&trace), starts(&other_trace)), (4, 3));
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(project).unwrap();
}

#[test]
fn external_definition_reuses_its_source_with_project_initialization_options() {
    let (mut app, source, _, trace) = server_app("lsp-options-navigation", false);
    let target = sample_folder("lsp-options-target");
    let path = target.join("short.rs");
    let uri = winc_lsp::file_uri(&path).unwrap();
    app.config.lsp_commands.get_mut("rust").unwrap()[0]
        .line
        .push_str(&format!(" \"{uri}\""));
    let options = winc_config::project_config_path(&source);
    std::fs::create_dir_all(options.parent().unwrap()).unwrap();
    std::fs::write(
        &options,
        r#"{"lsp":{"servers":{"fake-ls":{"initializationOptions":{"fixture":true}}}}}"#,
    )
    .unwrap();
    next_run(&mut app);
    app.config.lsp_auto_start = Some(true);
    app.read_lsp_project(source.clone(), None);
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    assert!(!app.lsp_running());
    app.run_top_notice_action();
    wait_for(&mut app, |_| {
        opened_on(&trace, &source, &source.join("short.rs"))
    });
    assert!(
        std::fs::read_to_string(&trace)
            .unwrap()
            .contains(r#""initializationOptions":{"fixture":true}"#)
    );

    app.jump_to(0, 3, 0);
    app.go_to_definition();
    wait_for(&mut app, |_| {
        opened_on(&trace, &source, &path) || opened_on(&trace, &target, &path)
    });
    assert!(opened_on(&trace, &source, &path));
    assert_eq!(starts(&trace), 1);

    let id = app.editor.active().unwrap().id;
    std::fs::write(
        &options,
        r#"{"lsp":{"servers":{"fake-ls":{"initializationOptions":{"fixture":false}}}}}"#,
    )
    .unwrap();
    app.lsp_projects_changed(true, std::slice::from_ref(&options));
    wait_for(&mut app, |app| !app.lsp_running());
    assert!(!app.editor.document(id).unwrap().lsp_attached());
    assert!(methods(&trace).iter().any(|method| method == "shutdown"));
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(target).unwrap();
}

#[test]
fn adding_the_first_project_options_retires_the_borrowed_default_process() {
    use crate::app::NoticeAction;

    let (mut app, source, _, trace) = server_app("lsp-add-project-options", false);
    let target = sample_folder("lsp-add-project-options-target");
    let path = target.join("short.rs");
    let uri = winc_lsp::file_uri(&path).unwrap();
    let original = source.join("short.rs");
    app.config.lsp_commands.get_mut("rust").unwrap()[0]
        .line
        .push_str(&format!(" \"{uri}\""));
    app.read_lsp_project(source.clone(), None);
    next_run(&mut app);
    app.config.lsp_auto_start = Some(true);
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    wait_for(&mut app, |_| opened_on(&trace, &source, &original));
    app.jump_to(0, 3, 0);
    app.go_to_definition();
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().path.as_ref() == Some(&path)
            && opened_on(&trace, &source, &path)
    });
    let external = app.editor.active().unwrap().id;
    let options = winc_config::project_config_path(&source);
    std::fs::create_dir_all(options.parent().unwrap()).unwrap();
    std::fs::write(
        &options,
        r#"{"lsp":{"servers":{"fake-ls":{"initializationOptions":{"fixture":true}}}}}"#,
    )
    .unwrap();
    app.lsp_projects_changed(true, std::slice::from_ref(&options));
    wait_for(&mut app, |app| !app.lsp_running());
    assert!(methods(&trace).iter().any(|method| method == "shutdown"));
    assert!(!app.editor.document(external).unwrap().lsp_attached());
    assert!(app.notices.cards().iter().any(|card| card.live()
        && matches!(&card.action,
        Some(NoticeAction::EnableLsp(key)) if key.root == source && key.project.is_some())));
    assert_eq!(starts(&trace), 1);
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(target).unwrap();
}

#[test]
fn starting_a_second_server_keeps_the_borrowed_server_while_awaiting_approval() {
    use crate::app::{NoticeAction, input::context_menu::MenuCommand};

    let (mut app, source, key, trace) = server_app("lsp-mixed-navigation-confirmation", false);
    let target = sample_folder("lsp-mixed-navigation-target");
    let path = target.join("short.rs");
    let uri = winc_lsp::file_uri(&path).unwrap();
    let other_trace = source.join("other.jsonl");
    let other_program = source.join("other-ls");
    winc_backend::testing::write_script(&other_program, SERVER);
    let commands = app.config.lsp_commands.get_mut("rust").unwrap();
    let alt = commands[0]
        .line
        .replace(
            key.program.to_str().unwrap(),
            other_program.to_str().unwrap(),
        )
        .replace(trace.to_str().unwrap(), other_trace.to_str().unwrap());
    commands[0].line.push_str(&format!(" \"{uri}\""));
    commands.push(alt.into());
    let options = winc_config::project_config_path(&target);
    std::fs::create_dir_all(options.parent().unwrap()).unwrap();
    std::fs::write(
        &options,
        r#"{"lsp":{"servers":{"fake-ls":{"settings":{"fixture":true}}}}}"#,
    )
    .unwrap();
    app.read_lsp_project(target.clone(), None);
    next_run(&mut app);
    app.config.lsp_auto_start = Some(true);
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    let original = source.join("short.rs");
    wait_for(&mut app, |_| {
        opened_on(&trace, &source, &original) && opened_on(&other_trace, &source, &original)
    });
    app.jump_to(0, 3, 0);
    app.go_to_definition();
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().path.as_ref() == Some(&path)
            && opened_on(&trace, &source, &path)
    });
    let id = app.editor.active().unwrap().id;
    app.run_lsp_command(MenuCommand::LspStart, id);
    let offer = app
        .notices
        .cards()
        .iter()
        .find(|card| {
            card.live()
                && matches!(&card.action,
        Some(NoticeAction::EnableLsp(key)) if key.root == target && key.project.is_some())
        })
        .unwrap()
        .id;
    wait_for(&mut app, |_| opened_on(&other_trace, &target, &path));
    assert!(opened_on(&trace, &source, &path));
    assert_eq!(starts(&trace), 1);
    app.run_notice_action(offer);
    wait_for(&mut app, |_| {
        opened_on(&trace, &target, &path) && !opened_on(&trace, &source, &path)
    });
    assert!(opened_on(&other_trace, &target, &path));
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(target).unwrap();
}

#[test]
fn confirming_a_navigation_targets_project_options_starts_its_server() {
    use crate::app::{NoticeAction, input::context_menu::MenuCommand};

    let (mut app, source, target, trace, _) =
        external_definition_app("lsp-enable-navigation-target");
    let config = winc_config::project_config_path(&target);
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        r#"{"lsp":{"servers":{"fake-ls":{"settings":{"fixture":true}}}}}"#,
    )
    .unwrap();
    app.read_lsp_project(target.clone(), None);
    let path = target.join("short.rs");
    app.jump_to(0, 3, 0);
    app.go_to_definition();
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().path.as_ref() == Some(&path)
            && opened_on(&trace, &source, &path)
    });
    let id = app.editor.active().unwrap().id;
    app.run_lsp_command(MenuCommand::LspStart, id);
    assert!(app.editor.document(id).unwrap().lsp_attached());
    assert!(opened_on(&trace, &source, &path));
    let uri = winc_lsp::file_uri(&path).unwrap();
    let notice = app
        .notices
        .cards()
        .iter()
        .find(|notice| {
            notice.live()
                && matches!(&notice.action, Some(NoticeAction::EnableLsp(key))
                    if key.root == target && key.project.is_some()
                        && key.args.last().and_then(|arg| arg.to_str()) == Some(uri.as_str()))
        })
        .unwrap()
        .id;
    app.run_notice_action(notice);
    wait_for(&mut app, |_| {
        opened_on(&trace, &target, &path) && !opened_on(&trace, &source, &path)
    });
    assert!(!app.state.lsp.approved.is_empty());
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(target).unwrap();
}

/// 保留目标已运行的其他命令，同时复用来源；明确选择本项目时不重新启动现有进程。
#[test]
fn external_definition_keeps_other_running_servers_and_can_adopt_its_project() {
    use crate::app::input::context_menu::{MenuCommand, MenuEntry};

    let (mut app, source, project, trace, other_trace) =
        external_definition_app("lsp-definition-with-project-server");
    let other = app.config.lsp_commands["rust"][1].clone();
    app.config.lsp_commands.insert("c".into(), vec![other]);
    let c = project.join("helper.c");
    std::fs::write(&c, "int main(void) { return 0; }\n").unwrap();
    app.open_path(&c);
    wait_for(&mut app, |_| opened_on(&other_trace, &project, &c));

    app.open_path(&source.join("short.rs"));
    app.jump_to(0, 3, 0);
    app.go_to_definition();
    let path = project.join("short.rs");
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().path.as_ref() == Some(&path)
            && opened_on(&trace, &source, &path)
            && opened_on(&other_trace, &project, &path)
    });
    let id = app.editor.active().unwrap().id;
    assert_eq!((starts(&trace), starts(&other_trace)), (1, 2));

    app.open_path(&c);
    let other = app.editor.active().unwrap().id;
    app.run_lsp_command(MenuCommand::LspStart, other);
    let sibling = project.join("src/main.rs");
    app.open_path(&sibling);
    wait_for(&mut app, |_| opened_on(&trace, &project, &sibling));
    assert!(opened_on(&trace, &source, &path));
    app.open_path(&path);
    assert!(
        app.lsp_menu(id, true)
            .iter()
            .any(|entry| matches!(entry, MenuEntry::Item(MenuCommand::LspStart, true)))
    );
    app.run_lsp_command(MenuCommand::LspStart, id);
    wait_for(&mut app, |_| {
        opened_on(&trace, &project, &path)
            && opened_on(&other_trace, &project, &path)
            && !opened_on(&trace, &source, &path)
    });
    assert_eq!((starts(&trace), starts(&other_trace)), (2, 2));
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(project).unwrap();
}

/// 优先使用目标项目已运行的同类服务器，这次导航仍不得启动或询问其他命令。
#[test]
fn navigation_to_a_running_project_server_does_not_offer_other_commands() {
    let (mut app, source, project, trace, other_trace) =
        external_definition_app("lsp-definition-compatible-project-server");
    let compatible = app.config.lsp_commands["rust"][0].clone();
    app.config.lsp_commands.insert("c".into(), vec![compatible]);
    let c = project.join("helper.c");
    std::fs::write(&c, "int main(void) { return 0; }\n").unwrap();
    app.open_path(&c);
    wait_for(&mut app, |_| opened_on(&trace, &project, &c));

    app.config.lsp_auto_start = Some(false);
    app.open_path(&source.join("short.rs"));
    app.jump_to(0, 3, 0);
    app.go_to_definition();
    let target = project.join("short.rs");
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().path.as_ref() == Some(&target)
            && opened_on(&trace, &project, &target)
    });
    assert!(app.notices.is_empty());
    assert!(!opened_on(&trace, &source, &target));
    assert_eq!((starts(&trace), starts(&other_trace)), (2, 1));
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(project).unwrap();
}

/// 跳到已经按普通方式打开、尚未读取完的文件时，不改变项目选择。
#[test]
fn navigation_keeps_the_project_of_a_file_already_loading() {
    let (mut app, source, project, trace, other_trace) =
        external_definition_app("lsp-definition-already-loading");
    let path = project.join("short.rs");
    let index = app.editor.open_tab(&path);
    let id = app.editor.documents[index].id;
    let job = app.editor.begin_load(index).unwrap();
    let ticket = app.disk.loads.tickets.issue(id);

    app.open_path(&source.join("short.rs"));
    app.jump_to(0, 3, 0);
    app.go_to_definition();
    wait_for(&mut app, |app| app.editor.active().unwrap().id == id);
    assert!(app.editor.active().unwrap().is_pending());
    app.disk
        .loads
        .results
        .0
        .send((id, ticket, job.run()))
        .unwrap();
    app.poll_loads();
    wait_for(&mut app, |_| {
        opened_on(&trace, &project, &path) && opened_on(&other_trace, &project, &path)
    });
    assert_eq!((starts(&trace), starts(&other_trace)), (2, 2));
    finish_server_fixture(app, source);
    std::fs::remove_dir_all(project).unwrap();
}

/// 停止测试服务器并等到其进程退出，再删除记录和样本文件。
fn finish_server_fixture(mut app: App, dir: PathBuf) {
    app.stop_all_lsp();
    wait_for(&mut app, |app| !app.lsp_running());
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// 验证插件语言服务器在 `localBin` 指定的项目目录中找到程序：这样的程序来自项目，打开「启动
/// 所有项目的语言服务器」时也先询问，用户启用后才启动。
#[test]
fn plugin_servers_found_in_project_folders_ask_before_starting() {
    use winc_config::plugin::Permission;

    use crate::app::plugins::PluginCatalog;

    let dir = sample_folder("lsp-local-bin");
    let file = dir.join("short.rs");
    let script = dir.join("node_modules/.bin/fake-ls");
    let trace = dir.join("messages.jsonl");
    let uri = winc_lsp::file_uri(&file).unwrap();
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    winc_backend::testing::write_script(&script, SERVER);
    let command = format!("fake-ls {uri} {} ok", trace.display());
    let plugins = dir.join("plugins/ls");
    std::fs::create_dir_all(&plugins).unwrap();
    let manifest = format!(
        r#"{{"id":"ls","name":"LS","version":"1.0.0","winc":">=0.2.0","permissions":["process"],
        "contributes":{{"languageServers":[
            {{"language":"rust","command":{},"localBin":["node_modules/.bin"]}}
        ]}}}}"#,
        winc_config::Json::String(command).compact()
    );
    std::fs::write(plugins.join("plugin.json"), manifest).unwrap();
    let mut app = app_with(&file, false);
    app.config.lsp_enabled = Some(true);
    app.config.lsp_auto_start = Some(true);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("ls".into(), true);
    app.state
        .approve_plugin("ls", "1.0.0", &[Permission::Process]);
    let catalog = PluginCatalog::load(dir.join("plugins"), &[], || true);
    app.receive_plugins(Some(Arc::new(catalog)));
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    let key = ServerKey {
        root: dir.clone(),
        program: script,
        args: vec![uri.into(), trace.clone().into_os_string(), "ok".into()],
        options: None,
        user_options: None,
        overrides: Vec::new(),
        plugin_env: false,
        project: None,
        env: Vec::new(),
    };
    assert!(offers(&app, &key));
    assert_eq!(starts(&trace), 0);
    app.run_top_notice_action();
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().lsp_diagnostics(0..2).count() == 2
    });
    assert_eq!(app.state.lsp.approved.len(), 1);
    app.stop_all_lsp();
    wait_for(&mut app, |app| !app.lsp_running());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_project_config_keeps_the_last_approved_server_options() {
    let (mut app, dir, _, trace) = server_app("lsp-invalid-project-config", false);
    app.config.lsp_auto_start = Some(true);
    let project = winc_config::project_config_path(&dir);
    let file = dir.join("short.rs");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    std::fs::write(
        &project,
        r#"{"lsp":{"servers":{"fake-ls":{"initializationOptions":{"fixture":true}}}}}"#,
    )
    .unwrap();
    app.lsp_projects_changed(true, std::slice::from_ref(&project));
    assert!(!app.lsp_running());
    app.run_top_notice_action();
    wait_for(&mut app, |_| opened_on(&trace, &dir, &file));
    let frames = std::fs::read_to_string(&trace).unwrap();
    assert!(frames.contains(r#""initializationOptions":{"fixture":true}"#));

    for invalid in [
        "{",
        r#"{"lsp":{"servers":{"fake-ls":17}}}"#,
        r#"{"lsp":{"servers":17}}"#,
    ] {
        std::fs::write(&project, invalid).unwrap();
        app.lsp_projects_changed(true, std::slice::from_ref(&project));
        assert!(app.editor.active().unwrap().lsp_attached(), "{invalid}");
        assert_eq!(starts(&trace), 1);
        assert!(app.notices.cards().iter().any(|card| matches!(
            &card.action, Some(crate::app::NoticeAction::OpenConfig(path, ..)) if path == &project
        )));
    }

    std::fs::remove_file(&project).unwrap();
    app.lsp_projects_changed(true, std::slice::from_ref(&project));
    assert!(!app.editor.active().unwrap().lsp_attached());
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().lsp_diagnostics(0..2).count() == 2
    });
    // 两个测试进程同时追加日志，关闭消息可能插入初始化消息的一行。
    let frames = std::fs::read_to_string(&trace).unwrap();
    assert_eq!(frames.matches(r#""method":"initialize""#).count(), 2);
    assert_eq!(
        frames
            .matches(r#""initializationOptions":{"fixture":true}"#)
            .count(),
        1
    );
    finish_server_fixture(app, dir);
}
