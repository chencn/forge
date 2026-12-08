package app

import (
	"fmt"
	"path/filepath"

	"github.com/egoist/mygo"

	"github.com/chencn/forge/internal/document"
)

// OpenArgs 打开命令行参数里的文件，跳过选项与可执行文件自身。
func (a *App) OpenArgs(args []string) {
	for _, arg := range args {
		if len(arg) > 0 && arg[0] == '-' || filepath.Ext(arg) == ".exe" {
			continue
		}
		a.OpenPath(arg)
	}
}

// open 弹出打开对话框，逐个打开选中的文件。
func (a *App) open() {
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{
		Parent:      a.Window,
		Title:       "打开文件",
		ButtonLabel: "打开",
		Multiple:    true,
		Filters:     []mygo.FileFilter{{Name: "所有文件", Extensions: []string{"*"}}},
	})
	if err != nil {
		mygo.Dialog.Error("打开文件失败", err.Error())
		return
	}
	for _, path := range paths {
		a.OpenPath(path)
	}
}

// OpenPath 打开一个文件；已经打开的文档只切换过去。
func (a *App) OpenPath(path string) {
	abs, err := filepath.Abs(path)
	if err != nil {
		abs = path
	}
	for i, d := range a.docs {
		if d.Path != "" && filepath.Clean(d.Path) == filepath.Clean(abs) {
			a.active.Set(i)
			return
		}
	}
	d, err := document.Read(abs)
	if err != nil {
		mygo.Dialog.Error("打开文件失败", err.Error())
		return
	}
	a.applyEditorSettings(d)
	a.docs = append(a.docs, d)
	a.active.Set(len(a.docs) - 1)
}

// NewDoc 新建一个未命名文档。
func (a *App) NewDoc() {
	d := document.New("", "", document.UTF8)
	a.applyEditorSettings(d)
	a.docs = append(a.docs, d)
	a.active.Set(len(a.docs) - 1)
}

// applyEditorSettings 把配置里的编辑器偏好应用到新文档。
func (a *App) applyEditorSettings(d *document.Doc) {
	if a.settings.Editor.TabSize > 0 {
		d.Editor.TabSize = a.settings.Editor.TabSize
	}
}

// Save 保存当前文档；未命名文档先走另存为。
//
// 返回 true 表示保存成功或无需保存，false 表示用户取消或保存失败。
func (a *App) Save() bool {
	d := a.current()
	if d == nil {
		return true
	}
	if d.Path == "" {
		return a.SaveAs()
	}
	if err := d.Save(""); err != nil {
		mygo.Dialog.Error("保存失败", err.Error())
		return false
	}
	return true
}

// SaveAs 另存当前文档为选定路径。
//
// 返回 true 表示保存成功，false 表示取消或失败。
func (a *App) SaveAs() bool {
	d := a.current()
	if d == nil {
		return false
	}
	path, err := mygo.Dialog.Save(mygo.SaveDialogOptions{
		Parent:      a.Window,
		Title:       "另存为",
		ButtonLabel: "保存",
		DefaultPath: d.Path,
	})
	if err != nil {
		mygo.Dialog.Error("另存为失败", err.Error())
		return false
	}
	if path == "" {
		return false
	}
	if err := d.Save(path); err != nil {
		mygo.Dialog.Error("保存失败", err.Error())
		return false
	}
	return true
}

// saveAll 保存所有脏文档，供退出前调用。
//
// 任一文档保存失败或用户取消就返回 false，调用方据此放弃退出；
// 未命名文档会弹另存为对话框。
func (a *App) saveAll() bool {
	for _, d := range a.docs {
		if !d.IsDirty() {
			continue
		}
		a.active.Set(indexOf(a.docs, d))
		if d.Path == "" {
			if !a.SaveAs() {
				return false
			}
			continue
		}
		if err := d.Save(""); err != nil {
			mygo.Dialog.Error("保存失败", err.Error())
			return false
		}
	}
	return true
}

// indexOf 返回文档在页签里的下标，找不到时为 0。
func indexOf(docs []*document.Doc, target *document.Doc) int {
	for i, d := range docs {
		if d == target {
			return i
		}
	}
	return 0
}

// CloseActive 关闭当前文档，有未保存改动时先询问。
func (a *App) CloseActive() {
	d := a.current()
	if d == nil {
		return
	}
	if d.IsDirty() {
		res, err := mygo.Dialog.Message(mygo.MessageOptions{
			Parent:        a.Window,
			Type:          mygo.MessageWarning,
			Title:         "未保存的改动",
			Message:       fmt.Sprintf("“%s”有未保存的改动，是否保存？", d.Name()),
			Buttons:       []string{"保存", "不保存", "取消"},
			DefaultButton: 0,
			CancelButton:  2,
		})
		if err != nil {
			return
		}
		switch res.Button {
		case 0:
			if !a.Save() {
				return
			}
		case 1:
			// 放弃改动，继续关闭。
		default:
			return
		}
	}
	a.removeDoc(d)
}

// removeDoc 从页签里移除文档，并把当前页签夹到有效范围内。
func (a *App) removeDoc(d *document.Doc) {
	for i, other := range a.docs {
		if other != d {
			continue
		}
		a.docs = append(a.docs[:i], a.docs[i+1:]...)
		if i < a.active.Get() || a.active.Get() >= len(a.docs) {
			a.active.Set(max(0, min(i, len(a.docs)-1)))
		}
		return
	}
}
