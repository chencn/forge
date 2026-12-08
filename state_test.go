package main

import (
	"os"
	"path/filepath"
	"testing"
)

// TestFrameRoundTrip 验证窗口几何写入后能原样读回。
func TestFrameRoundTrip(t *testing.T) {
	path := filepath.Join(t.TempDir(), "Forge", "window.json")
	want := windowFrame{Width: 1440, Height: 900, X: 120, Y: 80, Maximized: true}
	if err := saveFrameTo(path, want); err != nil {
		t.Fatal(err)
	}
	if got := loadFrameFrom(path); got != want {
		t.Fatalf("读回 = %+v，应为 %+v", got, want)
	}
}

// TestFrameMissingFallsBack 验证状态文件不存在时回退默认几何。
func TestFrameMissingFallsBack(t *testing.T) {
	path := filepath.Join(t.TempDir(), "nope.json")
	if got := loadFrameFrom(path); got != defaultFrame() {
		t.Fatalf("读回 = %+v，应为默认 %+v", got, defaultFrame())
	}
}

// TestFrameCorruptFallsBack 验证损坏或过小的几何不会让窗口小到不可用。
func TestFrameCorruptFallsBack(t *testing.T) {
	dir := t.TempDir()
	corrupt := filepath.Join(dir, "corrupt.json")
	if err := os.WriteFile(corrupt, []byte("{not json"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := loadFrameFrom(corrupt); got != defaultFrame() {
		t.Fatalf("损坏文件读回 = %+v，应为默认", got)
	}
	tiny := filepath.Join(dir, "tiny.json")
	if err := os.WriteFile(tiny, []byte(`{"width":10,"height":10}`), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := loadFrameFrom(tiny); got != defaultFrame() {
		t.Fatalf("过小窗口读回 = %+v，应为默认", got)
	}
}
