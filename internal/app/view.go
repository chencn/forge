package app

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

var (
	// root 是整窗的纵向布局。
	root = s.Of(s.Direction(s.Vertical), s.Width(s.Fill), s.Height(s.Fill))
	// tabBar 是页签条：横向、可滚动区域之外的一行。
	tabBar = s.Of(s.Direction(s.Horizontal), s.Gap(2), s.Padding(6, 8), s.Align(s.Stretch),
		s.Background(s.Palette.Surface), s.BorderWidth(1), s.BorderColor(s.Palette.Border))
	// tabChip 是未选中的页签。
	tabChip = s.Of(s.Direction(s.Horizontal), s.Align(s.Center), s.Gap(6), s.Padding(6, 10), s.Radius(6),
		s.TextColor(s.Palette.TextMuted), s.Hover(s.Background(s.Palette.SurfaceHover)), s.Cursor(s.CursorPointer))
	// tabChipActive 是选中的页签。
	tabChipActive = s.Of(s.Direction(s.Horizontal), s.Align(s.Center), s.Gap(6), s.Padding(6, 10), s.Radius(6),
		s.TextColor(s.Palette.Text), s.FontWeight(s.Semibold), s.Background(s.Palette.SurfacePressed))
	// closeGlyph 是页签上的关闭按钮。
	closeGlyph = s.Of(s.TextColor(s.Palette.TextMuted), s.Padding(0, 4), s.Hover(s.TextColor(s.Palette.Text)), s.Cursor(s.CursorPointer))
	// toolbar 是工具栏：打开、保存和右侧的选项。
	toolbar = s.Of(s.Direction(s.Horizontal), s.Gap(8), s.Padding(6, 8), s.Align(s.Center),
		s.BorderWidth(1), s.BorderColor(s.Palette.Border))
	// status 是底部状态栏。
	status = s.Of(s.Direction(s.Horizontal), s.Gap(16), s.Padding(4, 12),
		s.BorderWidth(1), s.BorderColor(s.Palette.Border), s.Background(s.Palette.Surface))
	grow      = s.Grow(1)
	muted     = s.TextColor(s.Palette.TextMuted)
	small     = s.Of(s.FontSize(12), s.TextColor(s.Palette.TextMuted))
	editorBox = s.Of(s.Grow(1), s.Width(s.Fill), s.MinWidth(0), s.MinHeight(0))
	centered  = s.Of(s.Grow(1), s.Width(s.Fill), s.Align(s.Center), s.Justify(s.Center), s.Gap(8))
)

// View 每帧构建整个界面：页签条、工具栏、编辑器与状态栏。
func (a *App) View() {
	// 软换行开关对所有文档生效。
	ui.Effect(func() {
		wrap := a.wrap.Get()
		ui.Untrack(func() struct{} {
			for _, d := range a.docs {
				d.Editor.SoftWrap = wrap
				d.Editor.Refresh()
			}
			return struct{}{}
		})
	})
	a.updateTitle()
	ui.Column().Style(root).Children(func() {
		a.tabStrip()
		a.toolbar()
		ui.Dynamic(func() {
			d := a.current()
			ui.Untrack(func() struct{} {
				if d == nil {
					a.emptyState()
					return struct{}{}
				}
				editor.View(d.Editor).Style(editorBox).Focus()
				a.statusBar(d)
				return struct{}{}
			})
		})
	})
}

// updateTitle 在标题变化时更新窗口标题，并带上未保存标记。
//
// 在 Effect 里读取页签与未保存标记，二者变化时才会重新计算标题。
func (a *App) updateTitle() {
	ui.Effect(func() {
		title := "Forge"
		if i := a.active.Get(); i >= 0 && i < len(a.docs) {
			d := a.docs[i]
			title = d.Name() + " — Forge"
			if d.Modified != nil && d.Modified.Get() {
				title += " •"
			}
		}
		if a.Window == nil || title == a.title {
			return
		}
		a.title = title
		a.Window.SetTitle(title)
	})
}
