package main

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

// textEncoding 是文档在磁盘上的字符编码；读入时探测，写回时沿用，避免把
// 中文老项目里的 GBK 文件改成 UTF-8。
type textEncoding int

const (
	// encUTF8 表示文件是合法的 UTF-8。
	encUTF8 textEncoding = iota
	// encGB18030 表示文件按 GB18030（兼容 GBK/GB2312）解码和写回。
	encGB18030
)

// label 返回状态栏里显示的编码名称。
func (e textEncoding) label() string {
	if e == encGB18030 {
		return "GB18030"
	}
	return "UTF-8"
}

// doc 是一个打开的文档：磁盘上的路径、编码、编辑缓冲区与编辑器状态。
//
// original 保存打开时的文本，作为 editor.State.DiffBase，使编辑器在装订线
// 上标出相对磁盘的改动，等价于 Forge 里"未保存的改动行"。
type doc struct {
	// path 是文档的绝对路径，未命名文档为空。
	path string
	// enc 是写回磁盘时使用的编码。
	enc textEncoding
	// buffer 是编辑中的文本。
	buffer *editor.Buffer
	// original 是打开（或上次保存）时的文本，供差异标记使用。
	original *editor.Buffer
	// editor 是编辑器视图状态：选区、折叠、滚动位置和选项。
	editor *editor.State
	// modified 跟随未保存的改动，供标签页上的圆点使用。
	modified *ui.Memo[bool]
}

// newDoc 用文本 text 建立一个文档，path 为空时是未命名文档。
func newDoc(path, text string, enc textEncoding) *doc {
	lang := editor.LanguageForText(filepath.Base(path), text)
	d := &doc{path: path, enc: enc}
	d.original = editor.NewBuffer(text)
	d.buffer = editor.NewBuffer(text)
	d.original.SetLanguage(lang)
	d.buffer.SetLanguage(lang)
	d.editor = &editor.State{
		Buffer:     d.buffer,
		DiffBase:   d.original,
		WrapGuides: []int{100},
		// IndentDetect 让编辑器按缓冲区内容推断缩进，与 Forge 的自动探测一致。
		Indent: editor.IndentDetect,
	}
	return d
}

// readDoc 读取 path 并建立文档：UTF-8 直接使用，其余按 GB18030 解码，
// 解码失败时按 UTF-8 兜底，避免打不开文件。
func readDoc(path string) (*doc, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	if utf8.Valid(data) {
		return newDoc(path, string(data), encUTF8), nil
	}
	text, decodeErr := simplifiedchinese.GB18030.NewDecoder().String(string(data))
	if decodeErr != nil {
		return newDoc(path, strings.ToValidUTF8(string(data), "\uFFFD"), encUTF8), nil
	}
	return newDoc(path, text, encGB18030), nil
}

// name 返回标签页上显示的名字：有路径时取文件名，未命名文档取编号名。
func (d *doc) name() string {
	if d.path == "" {
		return "未命名"
	}
	return filepath.Base(d.path)
}

// title 返回标签页上的完整标题，有未保存改动时带一个圆点。
func (d *doc) title() string {
	if d.isDirty() {
		return d.name() + " •"
	}
	return d.name()
}

// isDirty 报告文档是否有未保存的改动。
func (d *doc) isDirty() bool {
	return d.buffer.Modified()
}

// save 把缓冲区写回磁盘；path 非空时先改写到该路径（另存为）。
//
// 写盘成功后同时把 original 重置为当前文本，使差异标记清空。
func (d *doc) save(path string) error {
	if path != "" {
		d.path = path
	}
	if d.path == "" {
		return errors.New("未命名文档没有保存路径")
	}
	text := d.buffer.String()
	data := []byte(text)
	if d.enc == encGB18030 {
		encoded, err := simplifiedchinese.GB18030.NewEncoder().String(text)
		if err != nil {
			return err
		}
		data = []byte(encoded)
	}
	if err := os.WriteFile(d.path, data, 0o644); err != nil {
		return err
	}
	d.buffer.MarkSaved()
	d.original.Reset(text)
	return nil
}

// lineEnding 返回状态栏显示的换行风格名。
func (d *doc) lineEnding() string {
	return map[string]string{"\n": "LF", "\r\n": "CRLF", "\r": "CR"}[d.buffer.LineEnding()]
}
