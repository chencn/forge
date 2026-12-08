// Package main 是 Forge 的原生版外壳：用 MyGo 绘制界面，不启动 webview。
//
// 这一版只实现文本编辑器：打开、编辑、保存、另存为、多标签切换、语法高亮、
// 相对磁盘的差异标记与状态栏；资源管理器、Git、终端、AI 等模块后续接入。
//
//	go run ./native             # 直接运行
//	go run ./native <文件路径>   # 启动时打开文件
package main

import (
	"log"
	"os"
	"strings"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
)

// main 建立窗口、安装菜单，并在命令行带路径时直接打开文件。
func main() {
	a := newApp()
	// 从文件管理器双击、或命令行关联打开的文件也走同一套打开逻辑。
	mygo.App.OnOpenFile(a.openPath)
	mygo.App.WhenReady(func() {
		a.window = mygo.NewWindow(mygo.WindowOptions{
			Title:   "Forge",
			Width:   1280,
			Height:  800,
			Content: ui.View(a.view),
		})
		a.installMenu()
		for _, arg := range os.Args[1:] {
			if strings.HasPrefix(arg, "-") {
				continue
			}
			a.openPath(arg)
		}
	})
	if err := mygo.App.Run(); err != nil {
		log.Fatal(err)
	}
}

// installMenu 安装原生菜单：应用菜单、文件菜单、编辑菜单与窗口菜单。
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
		}},
		{Role: mygo.RoleEditMenu},
		{Role: mygo.RoleWindowMenu},
	}))
}
