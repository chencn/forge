// Package settings 读取 1.x 留下的 settings.json。
//
// 文件在 `%APPDATA%\app.forge.desktop\settings.json`，camelCase 字段，1.x 的
// 设置页整份写它。2.0 只读取桌面壳与编辑器启动需要的字段：读不到的字段退回
// 1.x 的默认值，不重写文件，避免把用户还没见过的字段抹掉。
package settings

import (
	"encoding/json"
	"os"
	"path/filepath"
)

// 1.x 的设置目录与文件名，沿用同一个位置才能继承用户已有配置。
const (
	dirName  = "app.forge.desktop"
	fileName = "settings.json"
)

// Editor 是编辑器启动时需要的一组偏好。
type Editor struct {
	FontSize   int    `json:"fontSize"`   // 正文字号（px），1.x 默认 13
	TabSize    int    `json:"tabSize"`    // 缩进宽度，1.x 默认 2
	Keymap     string `json:"keymap"`     // 快捷键方案：idea / eclipse
	SoftWrap   bool   `json:"softWrap"`   // 是否默认软换行
	SavePolicy string `json:"savePolicy"` // manual 手动保存 / blur 失焦保存
	SaveOnExit bool   `json:"saveOnExit"` // 退出前是否写回未保存改动
}

// Settings 是 2.0 关心的全局设置子集。
type Settings struct {
	CloseBehavior string `json:"closeBehavior"` // 点关闭：tray 收进托盘 / quit 退出
	Language      string `json:"language"`      // 界面语言：zh / zh-TW / en，空串跟随系统
	Editor        Editor `json:"editor"`
}

// Default 返回 1.x 的默认设置。
//
// 这些默认值抄自 1.x 的 Settings::default 与 EditorSettings::default，
// 少一个字段就会让新版本行为和旧版分叉。
func Default() Settings {
	return Settings{
		CloseBehavior: "tray",
		Editor: Editor{
			FontSize:   13,
			TabSize:    2,
			Keymap:     "idea",
			SavePolicy: "blur",
			SaveOnExit: true,
		},
	}
}

// Path 返回设置文件的绝对路径；系统配置目录不可用时为空。
func Path() string {
	dir, err := os.UserConfigDir()
	if err != nil {
		return ""
	}
	return filepath.Join(dir, dirName, fileName)
}

// Load 读取设置文件。
//
// 文件不存在、读不动或 JSON 坏了都返回默认值，不让应用起不来；JSON 里缺的
// 字段保留默认，多的字段忽略。
func Load() Settings {
	s := Default()
	path := Path()
	if path == "" {
		return s
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		return s
	}
	_ = json.Unmarshal(raw, &s)
	if s.CloseBehavior != "quit" {
		s.CloseBehavior = "tray"
	}
	if s.Editor.FontSize <= 0 {
		s.Editor.FontSize = Default().Editor.FontSize
	}
	if s.Editor.TabSize <= 0 {
		s.Editor.TabSize = Default().Editor.TabSize
	}
	if s.Editor.Keymap == "" {
		s.Editor.Keymap = Default().Editor.Keymap
	}
	return s
}
