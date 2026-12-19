use super::super::authoring::check;
use super::super::issue::{Expected, Issue, Reason};
use super::super::tests::expect;
use super::super::{MAX_PROJECT_FILE_SEGMENTS, Plugin};
use super::*;

const MANIFEST: &str = r#"{
  "id": "acme.run", "name": "Run", "version": "1.0.0", "winc": ">=0.2.0",
  "contributes": {
    "inputs": [
      {"key": "entry", "title": "Entry", "type": "file", "extensions": ["py"],
       "default": ["main.py", "src/*/__main__.py"]},
      {"key": "out", "title": "Out", "type": "folder", "default": ["build"]},
      {"key": "save", "title": "Save", "type": "saveFile", "default": ["out.txt"]},
      {"key": "name", "title": "Name", "type": "text", "default": ["app"]},
      {"key": "empty", "title": "Empty", "type": "file", "default": []},
      {"key": "many", "title": "Many", "type": "folder", "default": MANY},
      {"key": "rooted", "title": "Rooted", "type": "file", "default": ["/main.py"]},
      {"key": "parent", "title": "Parent", "type": "file", "default": ["src/../main.py"]},
      {"key": "variable", "title": "Variable", "type": "file", "default": ["${x}/main.py"]},
      {"key": "home", "title": "Home", "type": "folder", "default": ["~/work"]},
      {"key": "deep", "title": "Deep", "type": "folder", "default": ["a/b/c/d/e/f/g/h/i"]},
      {"key": "number", "title": "Number", "type": "file", "default": ["main.py", 1]}
    ]
  }
}"#;

fn manifest() -> String {
    let many: Vec<String> = (0..=MAX_DEFAULT_CANDIDATES)
        .map(|index| format!("\"dir{index}\""))
        .collect();
    MANIFEST.replace("MANY", &format!("[{}]", many.join(", ")))
}

#[test]
fn candidate_defaults_are_limited_to_file_and_folder_with_project_file_paths() {
    let text = manifest();
    let plugin = Plugin::parse(&text, "0.2.441").unwrap();
    let keys: Vec<&str> = plugin
        .inputs
        .iter()
        .map(|input| input.key.as_str())
        .collect();
    assert_eq!(keys, ["entry", "out"]);
    let candidates: Vec<&str> = plugin.inputs[0].default_candidates().collect();
    assert_eq!(candidates, ["main.py", "src/*/__main__.py"]);
    assert_eq!(
        plugin.inputs[0].resolve_default(|_| None, str::to_owned),
        None
    );

    let names = [
        "entry", "out", "save", "name", "empty", "many", "rooted", "parent", "variable", "home",
        "deep", "number",
    ];
    let problem = |index: usize, reason: Reason, at: Option<usize>| {
        let issue = Issue::from(reason);
        let issue = match at {
            Some(at) => issue.index(at),
            None => issue,
        };
        expect::named("inputs", index, names[index - 1], issue.at("default"))
    };
    let count = |index| problem(index, Reason::CandidateCount(MAX_DEFAULT_CANDIDATES), None);
    let path = |index, text: &str, at| {
        let shown = Json::String(text.into()).compact();
        problem(
            index,
            Reason::CandidatePath(shown, MAX_PROJECT_FILE_SEGMENTS),
            Some(at),
        )
    };
    let expected = [
        problem(3, Reason::Type(Expected::String), None),
        problem(4, Reason::Type(Expected::String), None),
        count(5),
        count(6),
        path(7, "/main.py", 0),
        path(8, "src/../main.py", 0),
        path(9, "${x}/main.py", 0),
        path(10, "~/work", 0),
        path(11, "a/b/c/d/e/f/g/h/i", 0),
        problem(
            12,
            Reason::CandidatePath("1".to_owned(), MAX_PROJECT_FILE_SEGMENTS),
            Some(1),
        ),
    ];
    assert_eq!(plugin.problems, expected);

    // 编辑器中的诊断落在无效的候选路径上。
    let problems = check(&text, "0.2.441");
    let rooted = problems
        .iter()
        .find(|problem| problem.message == expected[4])
        .unwrap();
    let line = text.lines().nth(rooted.start.line).unwrap();
    let column = line
        .chars()
        .take(rooted.start.column)
        .collect::<String>()
        .len();
    assert!(line[column..].starts_with("\"/main.py\""));
}
