// Package app 是 Forge 的应用层：页签条、工具栏、编辑器与状态栏，以及打开/保存/关闭。
//
// 界面全部由 MyGo 的原生 UI 绘制，不启动 webview；这一版只做文本编辑器，
// 资源管理器、Git、终端、AI 等模块后续接在同一个窗口框架里。
package app

import (
	"fmt"
	"path/filepath"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/plugins/updater"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"

	"github.com/chencn/forge/internal/desktopapp"
	"github.com/chencn/forge/internal/document"
	"github.com/chencn/forge/internal/settings"
)

// App 是 Forge 原生版的应用状态：打开的文档、当前页签，以及窗口与桌面壳。
type App struct {
	// Window 是主窗口，用于对话框的父窗口与标题更新。
	Window *mygo.Window
	// docs 是按打开顺序排列的文档，页签顺序与之相同。
	docs []*document.Doc
	// active 是当前页签的下标。
	active *ui.Signal[int]
	// wrap 是软换行开关，对所有文档生效。
	wrap *ui.Signal[bool]
	// title 记录最近一次设置的窗口标题，避免每帧重复调用 SetTitle。
	title string
	// shell 是托盘与窗口驻留的桌面壳。
	shell *desktopapp.Shell
	// editor 是 1.x settings.json 里的编辑器偏好。
	editorSettings settings.Editor
}

// New 建立空的应用状态。
func New() *App {
	s := settings.Load()
	return &App{
		active:         ui.NewSignal(0),
		wrap:           ui.NewSignal(s.Editor.SoftWrap),
		editorSettings: s.Editor,
	}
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

// AttachWindow 绑定主窗口并建立桌面壳。
//
// 必须在窗口创建之后、Setup 之前调用；closeBehavior 与 saveOnExit 来自
// 1.x 的 settings.json，托盘文案跟随其 language 字段。
func (a *App) AttachWindow(w *mygo.Window) {
	a.Window = w
	st := settings.Load()
	a.shell = desktopapp.New(w, st.CloseBehavior, st.Editor.SaveOnExit, st.Language,
		a.saveAll, func() {
			if a.current() == nil && len(a.docs) > 0 {
				a.active.Set(0)
			}
		})
}

// Shell 返回桌面壳，供 main 安装托盘。
func (a *App) Shell() *desktopapp.Shell { return a.shell }

// Show 把主窗口前置，供第二实例调用。
func (a *App) Show() {
	if a.Window == nil {
		return
	}
	a.Window.Show()
	a.Window.Focus()
}

// OpenArgs 打开命令行参数里的文件，跳过选项与可执行文件自身。
func (a *App) OpenArgs(args []string) {
	for _, arg := range args {
		if len(arg) > 0 && arg[0] == '-' || filepath.Ext(arg) == ".exe" {
			continue
		}
		a.OpenPath(arg)
	}
}

// current 返回当前文档，没有文档时为 nil。
func (a *App) current() *document.Doc {
	i := a.active.Get()
	if i < 0 || i >= len(a.docs) {
		return nil
	}
	return a.docs[i]
}

// View 每帧构建整个界面：页签条、工具栏、编辑器与状态栏。
func (a *App) View() {
	// 每个文档的未保存标记跟随其版本号，编辑后页签上的圆点会立刻出现。
	for _, d := range a.docs {
		d.Modified = ui.NewMemo(func() bool {
			d.Editor.Version()
			return d.Buffer.Modified()
		})
	}
	// 软换行开关对所有文档生效。
	ui.Effect(func() {
		wrap := a.wrap.Get()
		ui.Untrack(func() struct{} {
			for _, d := range a.docs {
				d.Editor.SoftWrap = wrap
				d.Editor.Refresh()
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
				editor.View(d.Editor).Style(editorBox).Focus()
				a.statusBar(d)
				return struct{}{}
			})
		})
	})
}

// tabStrip 画出页签条：点击切换，点 ✕ 关闭。
func (a *App) tabStrip() {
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
			ui.Row().Style(style).Role(ui.RoleTab).Label(d.Name()).
				OnClick(func() { a.active.Set(idx) }).Children(func() {
				ui.Text(func() string {
					if d.Modified != nil && d.Modified.Get() {
						return d.Name() + " •"
					}
					return d.Name()
				})
				ui.Text("✕").Style(closeGlyph).OnClick(func() {
					a.active.Set(idx)
					a.CloseActive()
				})
			})
		}
	})
}

// toolbar 画出工具栏。
func (a *App) toolbar() {
	ui.Row().Style(toolbar).Children(func() {
		ui.Button("打开…").OnClick(a.open)
		ui.Button("保存").OnClick(func() { a.Save() })
		ui.Button("另存为…").OnClick(func() { a.SaveAs() })
		ui.Box().Style(grow)
		ui.Switch(a.wrap, "软换行")
	})
}

// statusBar 画出底部状态栏：光标位置、选区数、缩进、编码、换行、语言与行数。
func (a *App) statusBar(d *document.Doc) {
	st := d.Editor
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
		ui.Text(d.Enc.Label()).Style(small)
		ui.Text(d.LineEnding()).Style(small)
		ui.Box().Style(grow)
		ui.Text(func() string {
			lang := "纯文本"
			if l := d.Buffer.Language(); l != nil {
				lang = l.Name
			}
			return fmt.Sprintf("%s · %d 行", lang, d.Buffer.LineCount())
		}).Style(small)
		if d.IsDirty() {
			ui.Text("未保存").Style(s.Of(small, s.TextColor(s.Palette.Accent)))
		}
	})
}

// emptyState 是没有打开文档时的占位页。
func (a *App) emptyState() {
	ui.Column().Style(centered).Children(func() {
		ui.Text("没有打开的文件").Style(s.FontSize(18), s.FontWeight(s.Bold))
		ui.Text("打开一个文件开始编辑。").Style(muted)
		ui.Button("打开…").OnClick(a.open)
	})
}

// updateTitle 在标题变化时更新窗口标题，并带上未保存标记。
//
// 在 Effect 里读取页签与未保存标记，二者变化时才会重新计算标题。
func (a *App) updateTitle() {
	ui.Effect(func() {
		title := "Forge"
		if i := a.active.Get(); i >= 0 && i < len(a.docs) {
			d := a.docs[i]
			title = d.Name() + " — Forge"
			if d.Modified != nil && d.Modified.Get() {
				title += " •"
			}
		}
		if a.Window == nil || title == a.title {
			return
		}
		a.title = title
		a.Window.SetTitle(title)
	})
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

// applyEditorSettings 把 1.x 的编辑器偏好应用到新文档。
func (a *App) applyEditorSettings(d *document.Doc) {
	if a.editorSettings.TabSize > 0 {
		d.Editor.TabSize = a.editorSettings.TabSize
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
// 未命名文档会弹另存为对话框，和 1.x 的退出保存一致。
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

// InstallMenu 安装原生菜单：应用菜单、文件、编辑、窗口与帮助。
//
// 菜单项文案与 1.x 的中文界面一致；快捷键由 Accelerator 声明，
// Windows 上同时显示在菜单项右侧。
func (a *App) InstallMenu() {
	mygo.App.SetMenu(mygo.NewMenu([]*mygo.MenuItem{
		{Role: mygo.RoleAppMenu},
		{Label: "文件", Submenu: []*mygo.MenuItem{
			{Label: "新建", Accelerator: "CmdOrCtrl+N", Click: func(*mygo.MenuItem, *mygo.Window) { a.NewDoc() }},
			{Label: "打开…", Accelerator: "CmdOrCtrl+O", Click: func(*mygo.MenuItem, *mygo.Window) { a.open() }},
			mygo.Separator(),
			{Label: "保存", Accelerator: "CmdOrCtrl+S", Click: func(*mygo.MenuItem, *mygo.Window) { a.Save() }},
			{Label: "另存为…", Accelerator: "CmdOrCtrl+Shift+S", Click: func(*mygo.MenuItem, *mygo.Window) { a.SaveAs() }},
			mygo.Separator(),
			{Label: "关闭", Accelerator: "CmdOrCtrl+W", Click: func(*mygo.MenuItem, *mygo.Window) { a.CloseActive() }},
			mygo.Separator(),
			{Label: "退出", Accelerator: "CmdOrCtrl+Q", Click: func(*mygo.MenuItem, *mygo.Window) {
				if a.shell != nil {
					a.shell.Quit()
				}
			}},
		}},
		{Role: mygo.RoleEditMenu},
		{Role: mygo.RoleWindowMenu},
		{Label: "帮助", Submenu: []*mygo.MenuItem{
			{Label: "检查更新…", Click: func(*mygo.MenuItem, *mygo.Window) { checkUpdates() }},
			{Role: mygo.RoleAbout},
		}},
	}))
}

// checkUpdates 打开更新窗口，检查与安装都由 updater 插件负责。
func checkUpdates() {
	updater.CheckForUpdates()
}
