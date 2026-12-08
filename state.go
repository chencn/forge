package main

import (
	"encoding/json"
	"os"
	"path/filepath"
)

// windowFrame 是窗口的几何状态：大小、位置与是否最大化，跨启动保存。
type windowFrame struct {
	Width     int  `json:"width"`
	Height    int  `json:"height"`
	X         int  `json:"x"`
	Y         int  `json:"y"`
	Maximized bool `json:"maximized"`
}

// defaultFrame 是首次启动（或状态文件损坏）时的窗口几何：1280×800，居中。
func defaultFrame() windowFrame {
	return windowFrame{Width: 1280, Height: 800}
}

// statePath 返回窗口状态文件：用户配置目录下的 Forge/window.json。
func statePath() (string, error) {
	dir, err := os.UserConfigDir()
	if err != nil {
		return "", err
	}
	return filepath.Join(dir, "Forge", "window.json"), nil
}

// loadFrame 读取上次退出时的窗口几何，读不到或不合理时回退到默认值。
func loadFrame() windowFrame {
	path, err := statePath()
	if err != nil {
		return defaultFrame()
	}
	return loadFrameFrom(path)
}

// loadFrameFrom 从指定文件读取窗口几何，供测试使用任意路径。
func loadFrameFrom(path string) windowFrame {
	data, err := os.ReadFile(path)
	if err != nil {
		return defaultFrame()
	}
	var f windowFrame
	if err := json.Unmarshal(data, &f); err != nil {
		return defaultFrame()
	}
	if f.Width < 640 || f.Height < 480 {
		return defaultFrame()
	}
	return f
}

// saveFrame 写入窗口几何；失败只影响下次启动的位置，不打断应用。
func saveFrame(f windowFrame) {
	path, err := statePath()
	if err != nil {
		return
	}
	_ = saveFrameTo(path, f)
}

// saveFrameTo 把窗口几何写到指定文件，必要时先建目录。
func saveFrameTo(path string, f windowFrame) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	data, err := json.MarshalIndent(f, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(path, append(data, '\n'), 0o644)
}
