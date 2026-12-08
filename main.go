// Package main 是 Forge 2.0 的入口：用 MyGo 绘制原生界面，主界面不启动 webview。
//
// 这一版只实现文本编辑器：打开、编辑、保存、另存为、多标签切换、语法高亮、
// 相对磁盘的差异标记与状态栏；资源管理器、Git、终端、AI 等模块后续接入。
//
//	go run .             # 直接运行
//	go run . <文件路径>   # 启动时打开文件
package main

import (
	_ "embed"
	"log"
	"os"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/plugins/updater"
	"github.com/egoist/mygo/ui"

	"github.com/chencn/forge/app"
	"github.com/chencn/forge/internal/desktopapp"
)

// appIcon 是窗口与托盘共用的应用图标，与 1.x 的 default_window_icon 同源。
//
//go:embed resources/icon.png
var appIcon []byte

// main 建立窗口、安装菜单与托盘，并在命令行带路径时直接打开文件。
//
// 只允许一个实例：第二个进程把参数转给已有实例后立即退出。
func main() {
	a := app.New()
	if !mygo.App.RequestSingleInstanceLock() {
		return
	}
	// 自动更新插件：后台检查、更新窗口与签名校验都由它提供。
	mygo.Use(updater.Plugin)
	// 从文件管理器双击、或命令行关联打开的文件也走同一套打开逻辑。
	mygo.App.OnOpenFile(a.OpenPath)
	// 第二次启动带着文件参数时，交给已在运行的实例打开并前置窗口。
	mygo.App.OnSecondInstance(func(args []string, _ string) {
		a.OpenArgs(args)
		a.Show()
	})
	mygo.App.WhenReady(func() {
		frame := desktopapp.LoadFrame()
		a.Window = mygo.NewWindow(mygo.WindowOptions{
			Title:     "Forge",
			Width:     frame.Width,
			Height:    frame.Height,
			X:         frame.X,
			Y:         frame.Y,
			MinWidth:  desktopapp.MinWidth,
			MinHeight: desktopapp.MinHeight,
			Content:   ui.View(a.View),
		})
		if frame.Maximized {
			a.Window.Maximize()
		}
		a.AttachWindow(a.Window)
		a.InstallMenu()
		a.Shell().Setup(appIcon)
		a.OpenArgs(os.Args[1:])
	})
	if err := mygo.App.Run(); err != nil {
		log.Fatal(err)
	}
}
