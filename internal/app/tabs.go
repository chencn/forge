package app

import (
	"github.com/egoist/mygo/ui"
)

// tabStrip 画出页签条：点击切换，点 ✕ 关闭。
func (a *App) tabStrip() {
	if len(a.docs) == 0 {
		return
	}
	ui.Row().Style(tabBar).Children(func() {
		for i, d := range a.docs {
			idx := i
			style := tabChip
			if i == a.active.Get() {
				style = tabChipActive
			}
			ui.Row().Style(style).Role(ui.RoleTab).Label(d.Name()).
				OnClick(func() { a.active.Set(idx) }).Children(func() {
				ui.Text(func() string {
					if d.Modified != nil && d.Modified.Get() {
						return d.Name() + " •"
					}
					return d.Name()
				})
				ui.Text("✕").Style(closeGlyph).OnClick(func() {
					a.active.Set(idx)
					a.CloseActive()
				})
			})
		}
	})
}
