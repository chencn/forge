package desktopapp

import (
	"time"

	"github.com/egoist/mygo"
)

// saveDelay 是拖动或缩放后写窗口几何的延迟，连续拖动只落最后一次。
const saveDelay = 500 * time.Millisecond

// Shell 是主窗口的桌面外壳：托盘图标、菜单、关闭行为与窗口几何。
//
// 旧版 1.x 的行为照搬自 `src-tauri/src/tray.rs`：托盘只有「显示主窗口」和
// 「退出」两项，左键点图标唤起窗口、右键弹菜单，关闭按设置收进托盘或退出。
type Shell struct {
	window        *mygo.Window // 主窗口
	tray          *mygo.Tray   // 通知区图标，创建失败时为 nil
	icon          []byte       // 托盘图标 PNG，与应用图标同源
	showID        string       // 托盘菜单「显示」项的 id
	quitID        string       // 托盘菜单「退出」项的 id
	closeBehavior string       // tray 或 quit
	saveOnExit    bool         // 退出前是否写回未保存改动
	lang          string       // 界面语言，决定托盘菜单文案
	onSaveAll     func() bool  // 退出前保存所有脏文档，返回 false 表示放弃退出
	onReveal      func()       // 唤起窗口时的额外动作（例如切换页签到首篇）
	quitting      bool         // 已发起退出，放行窗口关闭
	timer         *time.Timer  // 几何写盘去抖
}

// New 建立桌面外壳。
//
// closeBehavior 取 "tray" 或 "quit"；saveOnExit 为真时点退出先调 saveAll。
// saveAll 返回 false（保存失败或用户取消）就留在托盘不退出，与 1.x 的
// `app_cancel_exit` 一致。lang 为空时按中文显示；reveal 可为 nil。
func New(window *mygo.Window, closeBehavior string, saveOnExit bool, lang string, saveAll func() bool, reveal func()) *Shell {
	return &Shell{
		window:        window,
		closeBehavior: closeBehavior,
		saveOnExit:    saveOnExit,
		lang:          lang,
		onSaveAll:     saveAll,
		onReveal:      reveal,
		showID:        "show",
		quitID:        "quit",
	}
}

// Setup 安装托盘与窗口事件，用 icon 作为托盘图标。
//
// icon 必须与应用图标同源：1.x 用 default_window_icon，不另做一张 32×32 的图，
// 换一张会让任务栏和托盘里两颗图标看起来不是一个应用。
func (s *Shell) Setup(icon []byte) {
	s.icon = icon
	menu := mygo.NewMenu([]*mygo.MenuItem{
		{ID: s.showID, Label: s.showLabel(), Click: func(*mygo.MenuItem, *mygo.Window) { s.Reveal() }},
		{ID: s.quitID, Label: s.quitLabel(), Click: func(*mygo.MenuItem, *mygo.Window) { s.Quit() }},
	})
	if tray, err := mygo.NewTray(mygo.TrayOptions{
		ID:      "forge-tray",
		Icon:    icon,
		ToolTip: "Forge",
		Menu:    menu,
	}); err == nil {
		s.tray = tray
		// Windows 上左键只回调 OnClick、右键才弹菜单，正是 1.x 的
		// show_menu_on_left_click(false)。
		tray.OnClick(s.Reveal)
	}
	s.window.OnClose(func(e *mygo.CloseEvent) {
		if s.quitting {
			return
		}
		e.PreventDefault()
		s.SaveFrame()
		if s.closeBehavior == "quit" {
			s.Quit()
			return
		}
		s.window.Hide()
	})
	s.window.OnResize(s.scheduleSave)
	s.window.OnMove(s.scheduleSave)
}

// Reveal 把窗口从托盘或最小化状态叫回来并聚焦。
func (s *Shell) Reveal() {
	if s.window == nil {
		return
	}
	s.window.Show()
	s.window.Focus()
	if s.onReveal != nil {
		s.onReveal()
	}
}

// Quit 按设置保存后退出。
//
// saveOnExit 打开且存在脏文档时先走 onSaveAll；它返回 false 就把窗口叫回来，
// 让用户处理保存失败，不硬退。
func (s *Shell) Quit() {
	if s.saveOnExit && s.onSaveAll != nil && !s.onSaveAll() {
		s.Reveal()
		return
	}
	s.quitting = true
	s.SaveFrame()
	mygo.App.Quit()
}

// SaveFrame 读取当前窗口几何并写盘。
//
// 最大化时窗口尺寸是屏幕尺寸，恢复成这个尺寸会让下次启动占满屏幕，
// 所以最大化时只记最大化标记，保留上次的普通尺寸。
func (s *Shell) SaveFrame() {
	if s.window == nil {
		return
	}
	f := DefaultFrame()
	if !s.window.IsMaximized() {
		f.Width, f.Height = s.window.Size()
		f.X, f.Y = s.window.Position()
	}
	f.Maximized = s.window.IsMaximized()
	SaveFrame(f)
}

// scheduleSave 在窗口变化后延时写盘，连续拖动只写最后一次。
func (s *Shell) scheduleSave() {
	if s.timer != nil {
		s.timer.Stop()
	}
	s.timer = time.AfterFunc(saveDelay, s.SaveFrame)
}

// showLabel 返回托盘「显示」项的文案，跟随 1.x 的语言设置。
func (s *Shell) showLabel() string {
	if s.lang == "en" {
		return "Show main window"
	}
	return "显示主窗口"
}

// quitLabel 返回托盘「退出」项的文案，跟随 1.x 的语言设置。
func (s *Shell) quitLabel() string {
	if s.lang == "en" {
		return "Quit"
	}
	return "退出"
}
