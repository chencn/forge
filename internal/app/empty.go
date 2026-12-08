package app

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

// emptyState 是没有打开文档时的占位页。
func (a *App) emptyState() {
	ui.Column().Style(centered).Children(func() {
		ui.Text("没有打开的文件").Style(s.FontSize(18), s.FontWeight(s.Bold))
		ui.Text("打开一个文件开始编辑。").Style(muted)
		ui.Button("打开…").OnClick(a.open)
	})
}
