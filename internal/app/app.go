// Package app 是 Forge 的应用层：窗口、页签、编辑器、状态栏、菜单与托盘。
//
// 界面全部由 MyGo 的原生 UI 绘制，不启动 webview；这一版只做文本编辑器，
// 资源管理器、Git、终端、AI 等模块后续接在同一个窗口框架里。
package app

import (
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"

	"github.com/chencn/forge/internal/document"
	"github.com/chencn/forge/internal/settings"
)

// App 是 Forge 的应用状态：打开的文档、当前页签，以及窗口与托盘。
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
	// tray 是通知区图标与关闭行为。
	tray *Tray
	// settings 是启动时读到的设置，本次运行期间不再重读。
	settings settings.Settings
}

// New 读一次设置并建立空的应用状态。
func New() *App {
	st := settings.Load()
	return &App{
		active:   ui.NewSignal(0),
		wrap:     ui.NewSignal(st.Editor.SoftWrap),
		settings: st,
	}
}

// AttachWindow 绑定主窗口并安装托盘。
//
// 必须在窗口创建之后调用；closeBehavior 与 saveOnExit 决定关闭和退出行为，
// 托盘文案跟随 language。
func (a *App) AttachWindow(w *mygo.Window) {
	a.Window = w
	a.tray = newTray(w, a.settings.CloseBehavior, a.settings.Editor.SaveOnExit, a.settings.Language, a.saveAll)
}

// Tray 返回托盘，供 main 传入图标。
func (a *App) Tray() *Tray { return a.tray }

// Show 把主窗口前置，供第二实例调用。
func (a *App) Show() {
	if a.Window == nil {
		return
	}
	a.Window.Show()
	a.Window.Focus()
}

// current 返回当前文档，没有文档时为 nil。
func (a *App) current() *document.Doc {
	i := a.active.Get()
	if i < 0 || i >= len(a.docs) {
		return nil
	}
	return a.docs[i]
}
