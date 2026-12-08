package document

import (
	"strings"
	"unicode/utf8"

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

// decode 探测字节流的编码并解成文本。
//
// UTF-8 直接使用；其余按 GB18030 解码，解码失败时按 UTF-8 兜底，
// 避免因为一个坏字节打不开文件。
func decode(data []byte) (string, Encoding) {
	if utf8.Valid(data) {
		return string(data), UTF8
	}
	text, err := simplifiedchinese.GB18030.NewDecoder().String(string(data))
	if err != nil {
		return strings.ToValidUTF8(string(data), "\uFFFD"), UTF8
	}
	return text, GB18030
}
