use winc_core::{Change, EditKind, Selection, Transaction};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use super::*;

fn editor(text: &str) -> App {
    let mut app = blank_app(false);
    app.new_file();
    if !text.is_empty() {
        app.run(Command::Insert(text.into()));
        app.select(0, 0);
    }
    app
}

fn insert(app: &mut App, source: &str) {
    assert!(app.insert_code_snippet(source, None, Vec::new()).is_some());
}

fn key(app: &mut App, name: NamedKey, mods: ModifiersState) {
    app.pointer.modifiers = mods;
    assert!(app.snippet_key(&Key::Named(name)));
    app.pointer.modifiers = ModifiersState::empty();
}

fn tab(app: &mut App) {
    key(app, NamedKey::Tab, ModifiersState::empty());
}

fn ranges(app: &App) -> Vec<(usize, usize)> {
    app.editor
        .active()
        .unwrap()
        .selections()
        .0
        .iter()
        .map(|s| (s.from(), s.to()))
        .collect()
}

fn text(app: &App) -> String {
    app.editor
        .active()
        .unwrap()
        .text()
        .rope()
        .unwrap()
        .to_string()
}

#[test]
fn snippet_maps_other_edits_and_transforms_on_leaving() {
    let mut app = editor("prefix ");
    app.select(7, 7);
    insert(&mut app, r"(${1:x}) ${1/(.*)/${1:/upcase}/} ${2:y}");
    app.run(Command::Insert("élan".into()));
    let doc = app.editor.active_mut().unwrap();
    let change = Change {
        start: 0,
        removed: "prefix".into(),
        inserted: "pré".into(),
    };
    let after = winc_core::edit::shift_selection(doc.selection, std::slice::from_ref(&change));
    doc.apply(Transaction::new(
        vec![change],
        doc.selection,
        after,
        EditKind::Other,
    ));
    app.relayout();
    assert_eq!(ranges(&app), [(9, 9)]);
    tab(&mut app);
    assert_eq!(text(&app), "pré (élan) ÉLAN y");
    assert_eq!(ranges(&app), [(16, 17)]);
}

#[test]
fn snippet_multicursor_uses_each_context_and_undoes_together() {
    let mut app = editor("  one\n    two");
    let doc = app.editor.active_mut().unwrap();
    doc.set_indent_size(2);
    doc.set_selections(vec![Selection::new(2, 5), Selection::new(10, 13)], 1);
    insert(&mut app, "$TM_SELECTED_TEXT:$TM_CURRENT_WORD\n\t${1:x}");
    assert_eq!(text(&app), "  one:one\n    x\n    two:two\n      x");
    assert_eq!(ranges(&app), [(14, 15), (34, 35)]);
    app.run(Command::Undo);
    assert_eq!(text(&app), "  one\n    two");
    assert_eq!(ranges(&app), [(2, 5), (10, 13)]);
    assert!(app.snippet.is_none());
}
