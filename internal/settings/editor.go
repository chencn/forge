package settings

// Editor 是编辑器启动时需要的一组偏好。
type Editor struct {
	FontSize   int    `json:"fontSize"`   // 正文字号（px），默认 13
	TabSize    int    `json:"tabSize"`    // 缩进宽度，默认 2
	Keymap     string `json:"keymap"`     // 快捷键方案：idea / eclipse
	SoftWrap   bool   `json:"softWrap"`   // 是否默认软换行
	SavePolicy string `json:"savePolicy"` // manual 手动保存 / blur 失焦保存
	SaveOnExit bool   `json:"saveOnExit"` // 退出前是否写回未保存改动
}
