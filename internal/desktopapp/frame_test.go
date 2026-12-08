package desktopapp

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

// TestFrameRoundTrip 验证窗口几何写入后能原样读回，并保留文件里原有的其它键。
func TestFrameRoundTrip(t *testing.T) {
	path := filepath.Join(t.TempDir(), "app.forge.desktop", ".window-state.json")
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	existing := `{"main":{"width":1200,"height":800,"x":10,"y":20,"prev_x":1,"prev_y":2,"decorated":false}}`
	if err := os.WriteFile(path, []byte(existing), 0o644); err != nil {
		t.Fatal(err)
	}
	want := Frame{Width: 1440, Height: 900, X: 120, Y: 80, Maximized: true}
	if err := saveFrameTo(path, want); err != nil {
		t.Fatal(err)
	}
	if got := loadFrameFrom(path); got != want {
		t.Fatalf("读回 = %+v，应为 %+v", got, want)
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"prev_x", "prev_y", "decorated"} {
		if !bytes.Contains(raw, []byte(`"`+key+`"`)) {
			t.Fatalf("旧字段 %q 被覆盖掉了：%s", key, raw)
		}
	}
}

// TestFrameMissingFallsBack 验证状态文件不存在时回退默认几何。
func TestFrameMissingFallsBack(t *testing.T) {
	path := filepath.Join(t.TempDir(), "nope.json")
	if got := loadFrameFrom(path); got != DefaultFrame() {
		t.Fatalf("读回 = %+v，应为默认 %+v", got, DefaultFrame())
	}
}

// TestFrameCorruptFallsBack 验证损坏或过小的几何不会让窗口小到不可用。
func TestFrameCorruptFallsBack(t *testing.T) {
	dir := t.TempDir()
	corrupt := filepath.Join(dir, "corrupt.json")
	if err := os.WriteFile(corrupt, []byte("{not json"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := loadFrameFrom(corrupt); got != DefaultFrame() {
		t.Fatalf("损坏文件读回 = %+v，应为默认", got)
	}
	tiny := filepath.Join(dir, "tiny.json")
	if err := os.WriteFile(tiny, []byte(`{"main":{"width":10,"height":10}}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := loadFrameFrom(tiny); got != DefaultFrame() {
		t.Fatalf("过小窗口读回 = %+v，应为默认", got)
	}
}
