package app

import (
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/plugins/updater"
)

// InstallMenu 安装原生菜单：应用菜单、文件、编辑、窗口与帮助。
//
// 菜单项使用中文文案；快捷键由 Accelerator 声明，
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
			{Label: "退出", Accelerator: "CmdOrCtrl+Q", Click: func(*mygo.MenuItem, *mygo.Window) { a.tray.Quit() }},
		}},
		{Role: mygo.RoleEditMenu},
		{Role: mygo.RoleWindowMenu},
		{Label: "帮助", Submenu: []*mygo.MenuItem{
			{Label: "检查更新…", Click: func(*mygo.MenuItem, *mygo.Window) { updater.CheckForUpdates() }},
			{Role: mygo.RoleAbout},
		}},
	}))
}
