package app

import (
	"github.com/egoist/mygo/ui"
)

// toolbar 画出工具栏：打开、保存、另存为与软换行开关。
func (a *App) toolbar() {
	ui.Row().Style(toolbar).Children(func() {
		ui.Button("打开…").OnClick(a.open)
		ui.Button("保存").OnClick(func() { a.Save() })
		ui.Button("另存为…").OnClick(func() { a.SaveAs() })
		ui.Box().Style(grow)
		ui.Switch(a.wrap, "软换行")
	})
}
