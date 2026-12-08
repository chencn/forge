package main

import (
	"fmt"
	"path/filepath"

	"github.com/egoist/mygo"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

// app 是 Forge 原生版的应用状态：打开的文档、当前页签，以及窗口本身。
//
// 这一版只做文本编辑器：打开、编辑、保存、多标签、语法高亮与状态栏。
type app struct {
	// window 是主窗口，用于对话框的父窗口和标题更新。
	window *mygo.Window
	// docs 是按打开顺序排列的文档，页签顺序与之相同。
	docs []*doc
	// active 是当前页签的下标。
	active *ui.Signal[int]
	// wrap 是软换行开关，对所有文档生效。
	wrap *ui.Signal[bool]
	// title 记录最近一次设置的窗口标题，避免每帧重复调用 SetTitle。
	title string
	// desktop 是托盘与窗口驻留的桌面壳。
	desktop *desktop
}

// newApp 建立空的应用状态。
func newApp() *app {
	a := &app{active: ui.NewSignal(0), wrap: ui.NewSignal(false)}
	a.desktop = &desktop{app: a}
	return a
}

var (
	// root 是整窗的纵向布局。
	root = s.Of(s.Direction(s.Vertical), s.Width(s.Fill), s.Height(s.Fill))
	// tabBar 是页签条：横向、可滚动区域之外的一行。
	tabBar = s.Of(s.Direction(s.Horizontal), s.Gap(2), s.Padding(6, 8), s.Align(s.Stretch),
		s.Background(s.Palette.Surface), s.BorderWidth(1), s.BorderColor(s.Palette.Border))
	// tabChip 是未选中的页签。
	tabChip = s.Of(s.Direction(s.Horizontal), s.Align(s.Center), s.Gap(6), s.Padding(6, 10), s.Radius(6),
		s.TextColor(s.Palette.TextMuted), s.Hover(s.Background(s.Palette.SurfaceHover)), s.Cursor(s.CursorPointer))
	// tabChipActive 是选中的页签。
	tabChipActive = s.Of(s.Direction(s.Horizontal), s.Align(s.Center), s.Gap(6), s.Padding(6, 10), s.Radius(6),
		s.TextColor(s.Palette.Text), s.FontWeight(s.Semibold), s.Background(s.Palette.SurfacePressed))
	// closeGlyph 是页签上的关闭按钮。
	closeGlyph = s.Of(s.TextColor(s.Palette.TextMuted), s.Padding(0, 4), s.Hover(s.TextColor(s.Palette.Text)), s.Cursor(s.CursorPointer))
	// toolbar 是工具栏：打开、保存和右侧的选项。
	toolbar = s.Of(s.Direction(s.Horizontal), s.Gap(8), s.Padding(6, 8), s.Align(s.Center),
		s.BorderWidth(1), s.BorderColor(s.Palette.Border))
	// status 是底部状态栏。
	status = s.Of(s.Direction(s.Horizontal), s.Gap(16), s.Padding(4, 12),
		s.BorderWidth(1), s.BorderColor(s.Palette.Border), s.Background(s.Palette.Surface))
	grow      = s.Grow(1)
	muted     = s.TextColor(s.Palette.TextMuted)
	small     = s.Of(s.FontSize(12), s.TextColor(s.Palette.TextMuted))
	editorBox = s.Of(s.Grow(1), s.Width(s.Fill), s.MinWidth(0), s.MinHeight(0))
	centered  = s.Of(s.Grow(1), s.Width(s.Fill), s.Align(s.Center), s.Justify(s.Center), s.Gap(8))
)

// current 返回当前文档，没有文档时为 nil。
func (a *app) current() *doc {
	i := a.active.Get()
	if i < 0 || i >= len(a.docs) {
		return nil
	}
	return a.docs[i]
}

// view 每帧构建整个界面：页签条、工具栏、编辑器与状态栏。
func (a *app) view() {
	// 每个文档的未保存标记跟随其版本号，编辑后页签上的圆点会立刻出现。
	for _, d := range a.docs {
		d.modified = ui.NewMemo(func() bool {
			d.editor.Version()
			return d.buffer.Modified()
		})
	}
	// 软换行开关对所有文档生效。
	ui.Effect(func() {
		wrap := a.wrap.Get()
		ui.Untrack(func() struct{} {
			for _, d := range a.docs {
				d.editor.SoftWrap = wrap
				d.editor.Refresh()
			}
			return struct{}{}
		})
	})
	a.updateTitle()
	ui.Column().Style(root).Children(func() {
		a.tabStrip()
		a.toolbar()
		ui.Dynamic(func() {
			d := a.current()
			ui.Untrack(func() struct{} {
				if d == nil {
					a.emptyState()
					return struct{}{}
				}
				editor.View(d.editor).Style(editorBox).Focus()
				a.statusBar(d)
				return struct{}{}
			})
		})
	})
}

// tabStrip 画出页签条：点击切换，点 ✕ 关闭。
func (a *app) tabStrip() {
	if len(a.docs) == 0 {
		return
	}
	ui.Row().Style(tabBar).Children(func() {
		for i, d := range a.docs {
			idx := i
			style := tabChip
			if i == a.active.Get() {
				style = tabChipActive
			}
			ui.Row().Style(style).Role(ui.RoleTab).Label(d.name()).
				OnClick(func() { a.active.Set(idx) }).Children(func() {
				ui.Text(func() string {
					if d.modified != nil && d.modified.Get() {
						return d.name() + " •"
					}
					return d.name()
				})
				ui.Text("✕").Style(closeGlyph).OnClick(func() {
					a.active.Set(idx)
					a.closeActive()
				})
			})
		}
	})
}

// toolbar 画出工具栏。
func (a *app) toolbar() {
	ui.Row().Style(toolbar).Children(func() {
		ui.Button("打开…").OnClick(a.open)
		ui.Button("保存").OnClick(func() { a.save() })
		ui.Button("另存为…").OnClick(func() { a.saveAs() })
		ui.Box().Style(grow)
		ui.Switch(a.wrap, "软换行")
	})
}

// statusBar 画出底部状态栏：光标位置、选区数、缩进、编码、换行、语言与行数。
func (a *app) statusBar(d *doc) {
	st := d.editor
	ui.Row().Style(status).Children(func() {
		ui.Text(func() string {
			pos := st.CursorPos()
			text := fmt.Sprintf("行 %d, 列 %d", pos.Line+1, pos.Col+1)
			if n := len(st.Selections()); n > 1 {
				text += fmt.Sprintf(" · %d 处选区", n)
			}
			return text
		}).Style(small)
		ui.Text(func() string {
			if st.Indent == editor.IndentTabs {
				return fmt.Sprintf("制表符 %d", st.TabSize)
			}
			return fmt.Sprintf("空格 %d", st.TabSize)
		}).Style(small)
		ui.Text(d.enc.label()).Style(small)
		ui.Text(d.lineEnding()).Style(small)
		ui.Box().Style(grow)
		ui.Text(func() string {
			lang := "纯文本"
			if l := d.buffer.Language(); l != nil {
				lang = l.Name
			}
			return fmt.Sprintf("%s · %d 行", lang, d.buffer.LineCount())
		}).Style(small)
		if d.isDirty() {
			ui.Text("未保存").Style(s.Of(small, s.TextColor(s.Palette.Accent)))
		}
	})
}

// emptyState 是没有打开文档时的占位页。
func (a *app) emptyState() {
	ui.Column().Style(centered).Children(func() {
		ui.Text("没有打开的文件").Style(s.FontSize(18), s.FontWeight(s.Bold))
		ui.Text("打开一个文件开始编辑。").Style(muted)
		ui.Button("打开…").OnClick(a.open)
	})
}

// updateTitle 在标题变化时更新窗口标题，并带上未保存标记。
//
// 在 Effect 里读取页签与未保存标记，二者变化时才会重新计算标题。
func (a *app) updateTitle() {
	ui.Effect(func() {
		title := "Forge"
		if i := a.active.Get(); i >= 0 && i < len(a.docs) {
			d := a.docs[i]
			title = d.name() + " — Forge"
			if d.modified != nil && d.modified.Get() {
				title += " •"
			}
		}
		if a.window == nil || title == a.title {
			return
		}
		a.title = title
		a.window.SetTitle(title)
	})
}

// open 弹出打开对话框，逐个打开选中的文件。
func (a *app) open() {
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{
		Parent:      a.window,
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
		a.openPath(path)
	}
}

// openPath 打开一个文件；已经打开的文档只切换过去。
func (a *app) openPath(path string) {
	abs, err := filepath.Abs(path)
	if err != nil {
		abs = path
	}
	for i, d := range a.docs {
		if d.path != "" && filepath.Clean(d.path) == filepath.Clean(abs) {
			a.active.Set(i)
			return
		}
	}
	d, err := readDoc(abs)
	if err != nil {
		mygo.Dialog.Error("打开文件失败", err.Error())
		return
	}
	a.docs = append(a.docs, d)
	a.active.Set(len(a.docs) - 1)
}

// newDoc 新建一个未命名文档。
func (a *app) newDoc() {
	d := newDoc("", "", encUTF8)
	a.docs = append(a.docs, d)
	a.active.Set(len(a.docs) - 1)
}

// save 保存当前文档；未命名文档先走另存为。
//
// @returns 保存成功或无需保存时为 true，用户取消时为 false。
func (a *app) save() bool {
	d := a.current()
	if d == nil {
		return true
	}
	if d.path == "" {
		return a.saveAs()
	}
	if err := d.save(""); err != nil {
		mygo.Dialog.Error("保存失败", err.Error())
		return false
	}
	return true
}

// saveAs 另存当前文档为选定路径。
//
// @returns 保存成功时为 true，取消或失败时为 false。
func (a *app) saveAs() bool {
	d := a.current()
	if d == nil {
		return false
	}
	path, err := mygo.Dialog.Save(mygo.SaveDialogOptions{
		Parent:      a.window,
		Title:       "另存为",
		ButtonLabel: "保存",
		DefaultPath: d.path,
	})
	if err != nil {
		mygo.Dialog.Error("另存为失败", err.Error())
		return false
	}
	if path == "" {
		return false
	}
	if err := d.save(path); err != nil {
		mygo.Dialog.Error("保存失败", err.Error())
		return false
	}
	return true
}

// closeActive 关闭当前文档，有未保存改动时先询问。
func (a *app) closeActive() {
	d := a.current()
	if d == nil {
		return
	}
	if d.isDirty() {
		res, err := mygo.Dialog.Message(mygo.MessageOptions{
			Parent:        a.window,
			Type:          mygo.MessageWarning,
			Title:         "未保存的改动",
			Message:       fmt.Sprintf("“%s”有未保存的改动，是否保存？", d.name()),
			Buttons:       []string{"保存", "不保存", "取消"},
			DefaultButton: 0,
			CancelButton:  2,
		})
		if err != nil {
			return
		}
		switch res.Button {
		case 0:
			if !a.save() {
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
func (a *app) removeDoc(d *doc) {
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
