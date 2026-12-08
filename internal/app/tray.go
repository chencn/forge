package app

import (
	"time"

	"github.com/egoist/mygo"
)

// traySaveDelay 是拖动或缩放后写窗口几何的延迟，连续拖动只落最后一次。
const traySaveDelay = 500 * time.Millisecond

// Tray 是通知区图标与窗口关闭行为。
//
// 菜单只有「显示主窗口」和「退出」两项，左键点图标唤起窗口、右键弹菜单；
// 关闭按设置收进托盘或退出，退出前按设置保存所有脏文档。
type Tray struct {
	window        *mygo.Window // 主窗口
	icon          *mygo.Tray   // 通知区图标，创建失败时为 nil
	showID        string       // 菜单「显示」项的 id
	quitID        string       // 菜单「退出」项的 id
	closeBehavior string       // tray 或 quit
	saveOnExit    bool         // 退出前是否写回未保存改动
	lang          string       // 界面语言，决定菜单文案
	onSaveAll     func() bool  // 退出前保存所有脏文档，返回 false 表示放弃退出
	quitting      bool         // 已发起退出，放行窗口关闭
	timer         *time.Timer  // 几何写盘去抖
}

// newTray 建立通知区图标与关闭行为。
//
// closeBehavior 取 "tray" 或 "quit"；saveOnExit 为真时点退出先调 saveAll，
// 它返回 false（保存失败或用户取消）就留在托盘不退出；lang 为空按中文。
func newTray(window *mygo.Window, closeBehavior string, saveOnExit bool, lang string, saveAll func() bool) *Tray {
	return &Tray{
		window:        window,
		closeBehavior: closeBehavior,
		saveOnExit:    saveOnExit,
		lang:          lang,
		onSaveAll:     saveAll,
		showID:        "show",
		quitID:        "quit",
	}
}

// Setup 安装托盘图标与窗口事件，用 icon 作为图标。
//
// icon 必须与应用图标同源：不另做一张 32×32 的图，否则任务栏和托盘里
// 两颗图标看起来不是一个应用。
func (t *Tray) Setup(icon []byte) {
	menu := mygo.NewMenu([]*mygo.MenuItem{
		{ID: t.showID, Label: t.showLabel(), Click: func(*mygo.MenuItem, *mygo.Window) { t.Reveal() }},
		{ID: t.quitID, Label: t.quitLabel(), Click: func(*mygo.MenuItem, *mygo.Window) { t.Quit() }},
	})
	if iconTray, err := mygo.NewTray(mygo.TrayOptions{
		ID:      "forge-tray",
		Icon:    icon,
		ToolTip: "Forge",
		Menu:    menu,
	}); err == nil {
		t.icon = iconTray
		// Windows 上左键只回调 OnClick、右键才弹菜单，正好是「左键唤起、
		// 右键菜单」的交互。
		iconTray.OnClick(t.Reveal)
	}
	t.window.OnClose(func(e *mygo.CloseEvent) {
		if t.quitting {
			return
		}
		e.PreventDefault()
		t.saveFrame()
		if t.closeBehavior == "quit" {
			t.Quit()
			return
		}
		t.window.Hide()
	})
	t.window.OnResize(t.scheduleSave)
	t.window.OnMove(t.scheduleSave)
}

// Reveal 把窗口从托盘或最小化状态叫回来并聚焦。
func (t *Tray) Reveal() {
	if t.window == nil {
		return
	}
	t.window.Show()
	t.window.Focus()
}

// Quit 按设置保存后退出。
//
// saveOnExit 打开且存在脏文档时先走 onSaveAll；它返回 false 就把窗口叫回来，
// 让用户处理保存失败，不硬退。
func (t *Tray) Quit() {
	if t.saveOnExit && t.onSaveAll != nil && !t.onSaveAll() {
		t.Reveal()
		return
	}
	t.quitting = true
	t.saveFrame()
	mygo.App.Quit()
}

// saveFrame 读取当前窗口几何并写盘。
//
// 最大化时窗口尺寸是屏幕尺寸，恢复成这个尺寸会让下次启动占满屏幕，
// 所以最大化时只记最大化标记，保留上次的普通尺寸。
func (t *Tray) saveFrame() {
	if t.window == nil {
		return
	}
	f := DefaultFrame()
	if !t.window.IsMaximized() {
		f.Width, f.Height = t.window.Size()
		f.X, f.Y = t.window.Position()
	}
	f.Maximized = t.window.IsMaximized()
	SaveFrame(f)
}

// scheduleSave 在窗口变化后延时写盘，连续拖动只写最后一次。
func (t *Tray) scheduleSave() {
	if t.timer != nil {
		t.timer.Stop()
	}
	t.timer = time.AfterFunc(traySaveDelay, t.saveFrame)
}

// showLabel 返回「显示」项的文案，跟随语言设置。
func (t *Tray) showLabel() string {
	if t.lang == "en" {
		return "Show main window"
	}
	return "显示主窗口"
}

// quitLabel 返回「退出」项的文案，跟随语言设置。
func (t *Tray) quitLabel() string {
	if t.lang == "en" {
		return "Quit"
	}
	return "退出"
}
