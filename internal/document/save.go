package document

import (
	"errors"
	"os"

	"golang.org/x/text/encoding/simplifiedchinese"
)

// Save 把缓冲区写回磁盘；path 非空时先改写到该路径（另存为）。
//
// 写盘成功后把 Original 重置为当前文本，使差异标记清空；
// 未命名文档没有路径时返回 error。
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
