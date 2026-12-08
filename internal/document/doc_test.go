package document

import (
	"os"
	"path/filepath"
	"testing"

	"github.com/egoist/mygo/ui/editor"
	"golang.org/x/text/encoding/simplifiedchinese"
)

// writeTemp 写入一个临时文件并返回其路径。
func writeTemp(t *testing.T, name string, data []byte) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), name)
	if err := os.WriteFile(path, data, 0o644); err != nil {
		t.Fatal(err)
	}
	return path
}

// TestReadUTF8 验证 UTF-8 文件按原样读入编辑器。
func TestReadUTF8(t *testing.T) {
	path := writeTemp(t, "a.txt", []byte("第一行\n第二行\n"))
	d, err := Read(path)
	if err != nil {
		t.Fatal(err)
	}
	if d.Enc != UTF8 {
		t.Fatalf("编码 = %v，应为 UTF-8", d.Enc)
	}
	if got := d.Buffer.String(); got != "第一行\n第二行\n" {
		t.Fatalf("文本 = %q", got)
	}
	if d.IsDirty() {
		t.Fatal("刚打开的文档不应是未保存状态")
	}
	if d.LineEnding() != "LF" {
		t.Fatalf("换行 = %q，应为 LF", d.LineEnding())
	}
}

// TestReadGB18030 验证 GBK 文件按 GB18030 解码，中文不乱码。
func TestReadGB18030(t *testing.T) {
	encoded, err := simplifiedchinese.GB18030.NewEncoder().String("中文注释\n第二行\n")
	if err != nil {
		t.Fatal(err)
	}
	path := writeTemp(t, "gbk.txt", []byte(encoded))
	d, err := Read(path)
	if err != nil {
		t.Fatal(err)
	}
	if d.Enc != GB18030 {
		t.Fatalf("编码 = %v，应为 GB18030", d.Enc)
	}
	if got := d.Buffer.String(); got != "中文注释\n第二行\n" {
		t.Fatalf("文本 = %q", got)
	}
}

// TestSaveKeepsGB18030 验证保存时沿用原编码，不会把 GBK 文件改成 UTF-8。
func TestSaveKeepsGB18030(t *testing.T) {
	encoded, err := simplifiedchinese.GB18030.NewEncoder().String("旧内容\n")
	if err != nil {
		t.Fatal(err)
	}
	path := writeTemp(t, "gbk.txt", []byte(encoded))
	d, err := Read(path)
	if err != nil {
		t.Fatal(err)
	}
	d.Buffer.Set("新内容\n")
	if !d.IsDirty() {
		t.Fatal("编辑后应为未保存状态")
	}
	if err := d.Save(""); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	want, err := simplifiedchinese.GB18030.NewEncoder().String("新内容\n")
	if err != nil {
		t.Fatal(err)
	}
	if string(data) != want {
		t.Fatalf("写回字节 = %q，应为 GB18030 编码", data)
	}
}

// TestSaveClearsDirty 验证保存后未保存标记清除，差异基线同步更新。
func TestSaveClearsDirty(t *testing.T) {
	path := writeTemp(t, "a.go", []byte("package main\n"))
	d, err := Read(path)
	if err != nil {
		t.Fatal(err)
	}
	d.Buffer.Edit(editor.Edit{Start: 0, End: 0, Text: "// 注释\n"})
	if !d.IsDirty() {
		t.Fatal("编辑后应为未保存状态")
	}
	if err := d.Save(""); err != nil {
		t.Fatal(err)
	}
	if d.IsDirty() {
		t.Fatal("保存后不应再是未保存状态")
	}
	if got := d.Original.String(); got != d.Buffer.String() {
		t.Fatalf("差异基线 = %q，应等于当前文本", got)
	}
}

// TestSaveAsChangesPath 验证另存为改写路径并写在新位置。
func TestSaveAsChangesPath(t *testing.T) {
	d := New("", "", UTF8)
	d.Buffer.Set("内容\n")
	if err := d.Save(""); err == nil {
		t.Fatal("未命名文档不带路径保存应报错")
	}
	target := filepath.Join(t.TempDir(), "new.txt")
	if err := d.Save(target); err != nil {
		t.Fatal(err)
	}
	if d.Path != target {
		t.Fatalf("路径 = %q，应为 %q", d.Path, target)
	}
	data, err := os.ReadFile(target)
	if err != nil {
		t.Fatal(err)
	}
	if string(data) != "内容\n" {
		t.Fatalf("写出内容 = %q", data)
	}
}
