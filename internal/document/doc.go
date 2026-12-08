// Package document 是编辑器打开的文档模型：磁盘路径、字符编码、缓冲区与差异基线。
//
// 编码在读入时探测、写回时沿用，避免把中文老项目里的 GBK 文件改成 UTF-8。
package document

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"

	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"golang.org/x/text/encoding/simplifiedchinese"
)

// Encoding 是文档在磁盘上的字符编码。
type Encoding int

const (
	// UTF8 表示文件是合法的 UTF-8。
	UTF8 Encoding = iota
	// GB18030 表示文件按 GB18030（兼容 GBK/GB2312）解码和写回。
	GB18030
)

// Label 返回状态栏里显示的编码名称。
func (e Encoding) Label() string {
	if e == GB18030 {
		return "GB18030"
	}
	return "UTF-8"
}

// Doc 是一个打开的文档：磁盘上的路径、编码、编辑缓冲区与编辑器状态。
//
// Original 保存打开时的文本，作为 editor.State.DiffBase，使编辑器在装订线
// 上标出相对磁盘的改动，等价于 Forge 里「未保存的改动行」。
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
		// IndentDetect 让编辑器按缓冲区内容推断缩进，与 Forge 的自动探测一致。
		Indent: editor.IndentDetect,
	}
	return d
}

// Read 读取 path 并建立文档。
//
// UTF-8 直接使用；其余按 GB18030 解码，解码失败时按 UTF-8 兜底，
// 避免因为一个坏字节打不开文件。
func Read(path string) (*Doc, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	if utf8.Valid(data) {
		return New(path, string(data), UTF8), nil
	}
	text, decodeErr := simplifiedchinese.GB18030.NewDecoder().String(string(data))
	if decodeErr != nil {
		return New(path, strings.ToValidUTF8(string(data), "\uFFFD"), UTF8), nil
	}
	return New(path, text, GB18030), nil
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

// Save 把缓冲区写回磁盘；path 非空时先改写到该路径（另存为）。
//
// 写盘成功后把 Original 重置为当前文本，使差异标记清空。
func (d *Doc) Save(path string) error {
	if path != "" {
		d.Path = path
	}
	if d.Path == "" {
		return errors.New("未命名文档没有保存路径")
	}
	text := d.Buffer.String()
	data := []byte(text)
	if d.Enc == GB18030 {
		encoded, err := simplifiedchinese.GB18030.NewEncoder().String(text)
		if err != nil {
			return err
		}
		data = []byte(encoded)
	}
	if err := os.WriteFile(d.Path, data, 0o644); err != nil {
		return err
	}
	d.Buffer.MarkSaved()
	d.Original.Reset(text)
	return nil
}

// LineEnding 返回状态栏显示的换行风格名。
func (d *Doc) LineEnding() string {
	return map[string]string{"\n": "LF", "\r\n": "CRLF", "\r": "CR"}[d.Buffer.LineEnding()]
}
