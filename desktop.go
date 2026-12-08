package main

import (
	_ "embed"
	"time"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/plugins/updater"
)

// trayPNG 是托盘图标：32×32 像素，对应 16pt 的 Retina 尺寸。
//
//go:embed resources/tray.png
var trayPNG []byte

// desktop 是桌面壳的基础设施：托盘、窗口驻留与退出。
//
// 关闭窗口只把窗口收起来，进程留在托盘里；真正的退出只走托盘菜单、
// 应用菜单的退出项或 mygo.App.Quit。
type desktop struct {
	// app 指向应用状态，用于取窗口。
	app *app
	// tray 是通知区图标，创建失败时为 nil。
	tray *mygo.Tray
	// quitting 标记已经发起退出，此后放行窗口关闭事件。
	quitting bool
	// saveTimer 给窗口拖动、缩放后的保存做去抖，避免每帧写盘。
	saveTimer *time.Timer
}

// setup 在窗口创建后安装托盘与窗口事件。
func (d *desktop) setup() {
	w := d.app.window
	if tray, err := mygo.NewTray(mygo.TrayOptions{
		ID:      "forge",
		Icon:    trayPNG,
		ToolTip: "Forge",
		Menu:    d.trayMenu(),
	}); err == nil {
		d.tray = tray
		tray.OnClick(d.show)
	}
	// 点关闭按钮时收进托盘，而不是退出。
	w.OnClose(func(e *mygo.CloseEvent) {
		if d.quitting {
			return
		}
		e.PreventDefault()
		d.saveFrame()
		w.Hide()
	})
	w.OnResize(d.scheduleSave)
	w.OnMove(d.scheduleSave)
}

// show 把窗口从托盘里叫回来，最小化的窗口一并还原。
func (d *desktop) show() {
	w := d.app.window
	if w == nil {
		return
	}
	w.Show()
	w.Focus()
}

// quit 保存窗口状态后退出应用。
func (d *desktop) quit() {
	d.quitting = true
	d.saveFrame()
	mygo.App.Quit()
}

// trayMenu 构造托盘菜单：显示、检查更新、退出。
func (d *desktop) trayMenu() *mygo.Menu {
	return mygo.NewMenu([]*mygo.MenuItem{
		{Label: "显示 Forge", Click: func(*mygo.MenuItem, *mygo.Window) { d.show() }},
		{Label: "检查更新…", Click: func(*mygo.MenuItem, *mygo.Window) { updater.CheckForUpdates() }},
		mygo.Separator(),
		{Label: "退出 Forge", Click: func(*mygo.MenuItem, *mygo.Window) { d.quit() }},
	})
}

// scheduleSave 在窗口变化 500ms 后保存一次几何，连续拖动只写最后一次。
func (d *desktop) scheduleSave() {
	if d.saveTimer != nil {
		d.saveTimer.Stop()
	}
	d.saveTimer = time.AfterFunc(500*time.Millisecond, d.saveFrame)
}

// saveFrame 读取当前窗口几何并落盘。
//
// 最大化时窗口尺寸是屏幕尺寸，不适合作为下次的还原尺寸，因此记默认大小。
func (d *desktop) saveFrame() {
	w := d.app.window
	if w == nil {
		return
	}
	f := defaultFrame()
	if !w.IsMaximized() {
		f.Width, f.Height = w.Size()
		f.X, f.Y = w.Position()
	}
	f.Maximized = w.IsMaximized()
	saveFrame(f)
}
