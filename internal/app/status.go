package app

import (
	"fmt"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"

	"github.com/chencn/forge/internal/document"
)

// statusBar 画出底部状态栏：光标位置、选区数、缩进、编码、换行、语言与行数。
func (a *App) statusBar(d *document.Doc) {
	st := d.Editor
	ui.Row().Style(status).Children(func() {
		ui.Text(func() string {
			pos := st.CursorPos()
			text := fmt.Sprintf("行 %d, 列 %d", pos.Line+1, pos.Col+1)
			if n := len(st.Selections()); n > 1 {
				text += fmt.Sprintf(" · %d 处选区", n)
			}
			return text
		}).Style(small)
		ui.Text(func() string {
			if st.Indent == editor.IndentTabs {
				return fmt.Sprintf("制表符 %d", st.TabSize)
			}
			return fmt.Sprintf("空格 %d", st.TabSize)
		}).Style(small)
		ui.Text(d.Enc.Label()).Style(small)
		ui.Text(d.LineEnding()).Style(small)
		ui.Box().Style(grow)
		ui.Text(func() string {
			lang := "纯文本"
			if l := d.Buffer.Language(); l != nil {
				lang = l.Name
			}
			return fmt.Sprintf("%s · %d 行", lang, d.Buffer.LineCount())
		}).Style(small)
		if d.IsDirty() {
			ui.Text("未保存").Style(s.Of(small, s.TextColor(s.Palette.Accent)))
		}
	})
}
