// Package main 是 Forge 2.0 的入口：用 MyGo 绘制界面，主界面不启动 webview。
//
// 这一版只实现文本编辑器：打开、编辑、保存、另存为、多标签切换、语法高亮、
// 相对磁盘的差异标记与状态栏；资源管理器、Git、终端、AI 等模块后续接入。
//
// 桌面基础设施：托盘驻留、单实例、窗口几何记忆、原生菜单、自动更新。
//
//	go run .             # 直接运行
//	go run . <文件路径>   # 启动时打开文件
package main

import (
	"log"
	"os"
	"strings"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/plugins/updater"
	"github.com/egoist/mygo/ui"
)

// main 建立窗口、安装菜单与托盘，并在命令行带路径时直接打开文件。
//
// 只允许一个实例：第二个进程把参数转给已有实例后立即退出。
func main() {
	a := newApp()
	if !mygo.App.RequestSingleInstanceLock() {
		return
	}
	// 自动更新插件：后台检查、更新窗口与签名校验都由它提供。
	mygo.Use(updater.Plugin)
	// 从文件管理器双击、或命令行关联打开的文件也走同一套打开逻辑。
	mygo.App.OnOpenFile(a.openPath)
	// 第二次启动带着文件参数时，交给已在运行的实例打开并前置窗口。
	mygo.App.OnSecondInstance(func(args []string, _ string) {
		a.openArgs(args)
		a.show()
	})
	mygo.App.WhenReady(func() {
		frame := loadFrame()
		a.window = mygo.NewWindow(mygo.WindowOptions{
			Title:     "Forge",
			Width:     frame.Width,
			Height:    frame.Height,
			X:         frame.X,
			Y:         frame.Y,
			MinWidth:  720,
			MinHeight: 480,
			Content:   ui.View(a.view),
		})
		if frame.Maximized {
			a.window.Maximize()
		}
		a.installMenu()
		a.desktop.setup()
		a.openArgs(os.Args[1:])
	})
	if err := mygo.App.Run(); err != nil {
		log.Fatal(err)
	}
}

// openArgs 打开命令行参数里的文件，跳过选项与可执行文件自身。
func (a *app) openArgs(args []string) {
	for _, arg := range args {
		if strings.HasPrefix(arg, "-") || strings.HasSuffix(strings.ToLower(arg), ".exe") {
			continue
		}
		a.openPath(arg)
	}
}

// show 把主窗口前置，供第二实例与托盘点击调用。
func (a *app) show() {
	if a.window == nil {
		return
	}
	a.window.Show()
	a.window.Focus()
}

// installMenu 安装原生菜单：应用菜单、文件菜单、编辑菜单、窗口菜单与帮助菜单。
//
// 快捷键由菜单加速键声明，Windows 上同时显示在菜单项右侧。
func (a *app) installMenu() {
	mygo.App.SetMenu(mygo.NewMenu([]*mygo.MenuItem{
		{Role: mygo.RoleAppMenu},
		{Label: "文件", Submenu: []*mygo.MenuItem{
			{Label: "新建", Accelerator: "CmdOrCtrl+N", Click: func(*mygo.MenuItem, *mygo.Window) { a.newDoc() }},
			{Label: "打开…", Accelerator: "CmdOrCtrl+O", Click: func(*mygo.MenuItem, *mygo.Window) { a.open() }},
			mygo.Separator(),
			{Label: "保存", Accelerator: "CmdOrCtrl+S", Click: func(*mygo.MenuItem, *mygo.Window) { a.save() }},
			{Label: "另存为…", Accelerator: "CmdOrCtrl+Shift+S", Click: func(*mygo.MenuItem, *mygo.Window) { a.saveAs() }},
			mygo.Separator(),
			{Label: "关闭", Accelerator: "CmdOrCtrl+W", Click: func(*mygo.MenuItem, *mygo.Window) { a.closeActive() }},
			mygo.Separator(),
			{Label: "退出", Accelerator: "CmdOrCtrl+Q", Click: func(*mygo.MenuItem, *mygo.Window) { a.desktop.quit() }},
		}},
		{Role: mygo.RoleEditMenu},
		{Role: mygo.RoleWindowMenu},
		{Label: "帮助", Submenu: []*mygo.MenuItem{
			{Label: "检查更新…", Click: func(*mygo.MenuItem, *mygo.Window) { updater.CheckForUpdates() }},
			{Role: mygo.RoleAbout},
		}},
	}))
}
