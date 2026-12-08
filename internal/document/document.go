package document

import (
	"os"
	"path/filepath"

	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

// Doc 是一个打开的文档：磁盘上的路径、编码、编辑缓冲区与编辑器状态。
//
// Original 保存打开时的文本，作为 editor.State.DiffBase，使编辑器在装订线
// 上标出相对磁盘的改动，等价于「未保存的改动行」。
type Doc struct {
	Path     string         // 绝对路径，未命名文档为空
	Enc      Encoding       // 写回磁盘时使用的编码
	Buffer   *editor.Buffer // 编辑中的文本
	Original *editor.Buffer // 打开或上次保存时的文本，供差异标记使用
	Editor   *editor.State  // 编辑器视图状态：选区、折叠、滚动位置和选项
	Modified *ui.Memo[bool] // 跟随未保存改动，供页签圆点使用
}

// New 用文本 text 建立一个文档；path 为空时是未命名文档。
func New(path, text string, enc Encoding) *Doc {
	lang := editor.LanguageForText(filepath.Base(path), text)
	d := &Doc{Path: path, Enc: enc}
	d.Original = editor.NewBuffer(text)
	d.Buffer = editor.NewBuffer(text)
	d.Original.SetLanguage(lang)
	d.Buffer.SetLanguage(lang)
	d.Editor = &editor.State{
		Buffer:     d.Buffer,
		DiffBase:   d.Original,
		WrapGuides: []int{100},
		// IndentDetect 让编辑器按缓冲区内容推断缩进。
		Indent: editor.IndentDetect,
	}
	// 未保存标记跟随编辑器版本号，编辑后页签圆点与窗口标题立刻刷新。
	d.Modified = ui.NewMemo(func() bool {
		d.Editor.Version()
		return d.Buffer.Modified()
	})
	return d
}

// Read 读取 path 并建立文档；编码按 [decode] 的规则探测。
func Read(path string) (*Doc, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	text, enc := decode(data)
	return New(path, text, enc), nil
}

// Name 返回页签上显示的名字：有路径时取文件名，未命名文档取占位名。
func (d *Doc) Name() string {
	if d.Path == "" {
		return "未命名"
	}
	return filepath.Base(d.Path)
}

// Title 返回页签上的完整标题，有未保存改动时带一个圆点。
func (d *Doc) Title() string {
	if d.IsDirty() {
		return d.Name() + " •"
	}
	return d.Name()
}

// IsDirty 报告文档是否有未保存的改动。
func (d *Doc) IsDirty() bool {
	return d.Buffer.Modified()
}

// LineEnding 返回状态栏显示的换行风格名。
func (d *Doc) LineEnding() string {
	return map[string]string{"\n": "LF", "\r\n": "CRLF", "\r": "CR"}[d.Buffer.LineEnding()]
}
