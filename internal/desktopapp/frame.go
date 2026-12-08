// Package desktopapp 是桌面壳：托盘、窗口几何持久化、关闭与退出。
//
// 几何文件沿用 1.x 的 `.window-state.json`（`%APPDATA%\app.forge.desktop`），
// 这样从 1.x 升上来时窗口大小与位置不用重新设置；写入时只改已知字段，旧版
// 留下的 `prev_x`、`decorated` 等键原样保留。
package desktopapp

import (
	"encoding/json"
	"os"
	"path/filepath"
)

// 1.x 的窗口状态目录与文件名。
const (
	dirName   = "app.forge.desktop"
	stateName = ".window-state.json"
)

// 1.x 的窗口规格：tauri.conf.json 的 width/height 与 minWidth/minHeight。
const (
	// DefaultWidth 是首次启动的窗口宽（DIP），来自 1.x tauri.conf.json。
	DefaultWidth = 1280
	// DefaultHeight 是首次启动的窗口高（DIP），来自 1.x tauri.conf.json。
	DefaultHeight = 820
	// MinWidth 是窗口最小宽（DIP），来自 1.x tauri.conf.json。
	MinWidth = 760
	// MinHeight 是窗口最小高（DIP），来自 1.x tauri.conf.json。
	MinHeight = 500
)

// Frame 是一次启动要还原的窗口几何。
type Frame struct {
	Width     int  // 窗口宽（DIP）
	Height    int  // 窗口高（DIP）
	X         int  // 左上角横坐标（屏幕坐标）
	Y         int  // 左上角纵坐标（屏幕坐标）
	Maximized bool // 是否最大化启动
}

// DefaultFrame 返回 1.x 首次启动的几何：1280×820，由系统居中。
func DefaultFrame() Frame {
	return Frame{Width: DefaultWidth, Height: DefaultHeight}
}

// statePath 返回旧版窗口状态文件路径；系统配置目录不可用时为空。
func statePath() string {
	dir, err := os.UserConfigDir()
	if err != nil {
		return ""
	}
	return filepath.Join(dir, dirName, stateName)
}

// LoadFrame 读取上次退出时的窗口几何。
//
// 文件缺失、读不动、JSON 坏了或尺寸小于最小值都退回 [DefaultFrame]；
// 小于最小值时说明状态文件被写坏，按默认走比还原成一个 10×10 的窗口好。
func LoadFrame() Frame {
	return loadFrameFrom(statePath())
}

// loadFrameFrom 从指定文件读几何，测试用任意路径走同一套判定。
func loadFrameFrom(path string) Frame {
	if path == "" {
		return DefaultFrame()
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		return DefaultFrame()
	}
	var doc struct {
		Main struct {
			Width     int  `json:"width"`
			Height    int  `json:"height"`
			X         int  `json:"x"`
			Y         int  `json:"y"`
			Maximized bool `json:"maximized"`
		} `json:"main"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		return DefaultFrame()
	}
	f := Frame{
		Width:     doc.Main.Width,
		Height:    doc.Main.Height,
		X:         doc.Main.X,
		Y:         doc.Main.Y,
		Maximized: doc.Main.Maximized,
	}
	if f.Width < MinWidth || f.Height < MinHeight {
		return DefaultFrame()
	}
	return f
}

// SaveFrame 把当前窗口几何写回旧版状态文件。
//
// 只覆盖 width、height、x、y、maximized 五个键；1.x 写下的
// `prev_x`、`prev_y`、`decorated` 等原样保留，回退到 1.x 时还能用。
// 写失败不影响运行，最多下次启动回到默认位置。
func SaveFrame(f Frame) {
	if path := statePath(); path != "" {
		_ = saveFrameTo(path, f)
	}
}

// saveFrameTo 把几何合并进指定状态文件，必要时先建目录。
func saveFrameTo(path string, f Frame) error {
	state := map[string]any{}
	if raw, err := os.ReadFile(path); err == nil {
		_ = json.Unmarshal(raw, &state)
	}
	main, _ := state["main"].(map[string]any)
	if main == nil {
		main = map[string]any{}
	}
	main["width"] = f.Width
	main["height"] = f.Height
	main["x"] = f.X
	main["y"] = f.Y
	main["maximized"] = f.Maximized
	state["main"] = main
	data, err := json.MarshalIndent(state, "", "  ")
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	return os.WriteFile(path, append(data, '\n'), 0o644)
}
