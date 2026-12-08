// updatesign 用更新私钥给安装包做 minisign 签名，并生成应用内更新清单。
//
// 签名覆盖 BLAKE2b-512 预哈希，trusted comment 里带文件、版本与时间戳；
// 生成的签名先用同一把公钥验过，才写进清单。清单同时产出裸更新端点所需的
// 两种 Windows 条目（安装包与 NSIS 安装器指向同一个文件）。
//
// 用法：
//
//	go run ./tools/updatesign -key forge.key -file dist/forge-setup-2.0.0-amd64.exe \
//	    -version 2.0.0 -url https://github.com/chencn/forge/releases/download/v2.0.0/forge-setup-2.0.0-amd64.exe \
//	    -latest dist/latest.json -out dist/setup.sig
package main

import (
	"encoding/base64"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/chencn/forge/tools/internal/minikey"
)

// platformEntry 是清单里单个平台的下载信息。
type platformEntry struct {
	Signature string `json:"signature"` // base64 包一层的 minisign 签名文本
	URL       string `json:"url"`       // 安装包下载地址
}

// manifest 是应用内更新清单，`platforms` 按平台名索引。
type manifest struct {
	Version   string                   `json:"version"`         // 这一版的版本号
	Notes     string                   `json:"notes,omitempty"` // 更新说明
	PubDate   string                   `json:"pub_date"`        // 构建时间（RFC 3339，UTC）
	Platforms map[string]platformEntry `json:"platforms"`       // 平台名到下载信息
}

// 主流程：解密私钥、签名、自验、写出签名与清单。
func main() {
	key := flag.String("key", "", "minisign/rsign 私钥文件")
	file := flag.String("file", "", "要签名的安装包")
	version := flag.String("version", "", "这一版的版本号，写进 trusted comment 与清单")
	pubKey := flag.String("pub", "", "公钥文件（可选，用于核对与私钥配套）")
	url := flag.String("url", "", "安装包下载地址，写进清单")
	notes := flag.String("notes", "", "更新说明，写进清单")
	latest := flag.String("latest", "", "清单输出路径；留空则不生成清单")
	out := flag.String("out", "", "签名输出路径；内容为 base64 后的签名文本")
	stamp := flag.Int64("timestamp", 0, "trusted comment 里的时间戳；0 表示当前时间")
	name := flag.String("name", "", "trusted comment 里的文件名；留空取安装包文件名")
	password := flag.String("password", "", "私钥密码，留空表示空密码")
	flag.Parse()
	if *key == "" || *file == "" || *version == "" || *out == "" {
		flag.Usage()
		os.Exit(2)
	}

	secret, err := minikey.Load(*key, *password)
	if err != nil {
		fail(err)
	}
	if *pubKey != "" {
		checkPub(*pubKey, secret)
	}

	when := *stamp
	if when == 0 {
		when = time.Now().Unix()
	}
	fileName := *name
	if fileName == "" {
		fileName = filepath.Base(*file)
	}
	comment := fmt.Sprintf("timestamp:%d\tfile:%s\tversion:%s", when, fileName, *version)

	sigText, err := secret.SignFile(*file, comment)
	if err != nil {
		fail(err)
	}
	if err := minikey.VerifyFile(secret.Public(), *file, sigText); err != nil {
		fail(fmt.Errorf("签名自验失败: %w", err))
	}
	sigB64 := base64.StdEncoding.EncodeToString([]byte(sigText))
	if err := os.WriteFile(*out, []byte(sigB64+"\n"), 0o644); err != nil {
		fail(err)
	}

	if *latest != "" {
		if *url == "" {
			fail(fmt.Errorf("生成清单需要 -url"))
		}
		m := manifest{
			Version:   *version,
			Notes:     *notes,
			PubDate:   time.Unix(when, 0).UTC().Format(time.RFC3339),
			Platforms: map[string]platformEntry{},
		}
		for _, platform := range []string{"windows-x86_64", "windows-x86_64-nsis"} {
			m.Platforms[platform] = platformEntry{Signature: sigB64, URL: *url}
		}
		data, err := json.MarshalIndent(m, "", "  ")
		if err != nil {
			fail(err)
		}
		if err := os.WriteFile(*latest, append(data, '\n'), 0o644); err != nil {
			fail(err)
		}
	}

	fmt.Printf("version   %s\n", *version)
	fmt.Printf("comment   %s\n", comment)
	fmt.Printf("signature %s\n", *out)
	if *latest != "" {
		fmt.Printf("manifest  %s\n", *latest)
	}
}

// checkPub 核对公钥文件与私钥是否同一把钥匙，防止用错公钥签出无人认的包。
//
// 公钥文件是 minisign 格式（整份文本可被 base64 包一层），解出第二行后
// 第 10..42 字节就是 32 字节公钥。
func checkPub(path string, secret minikey.Secret) {
	raw, err := os.ReadFile(path)
	if err != nil {
		fail(err)
	}
	text := strings.TrimSpace(string(raw))
	if !strings.Contains(text, "untrusted comment") {
		decoded, decErr := base64.StdEncoding.DecodeString(text)
		if decErr != nil {
			fail(fmt.Errorf("%s 不是公钥文件: %w", path, decErr))
		}
		text = strings.TrimSpace(string(decoded))
	}
	lines := strings.Split(text, "\n")
	if len(lines) < 2 {
		fail(fmt.Errorf("%s 缺少公钥行", path))
	}
	body, err := base64.StdEncoding.DecodeString(strings.TrimSpace(lines[1]))
	if err != nil || len(body) != 42 {
		fail(fmt.Errorf("%s 的公钥行无效", path))
	}
	if string(body[10:42]) != string(secret.Public()) {
		fail(fmt.Errorf("%s 的公钥与私钥不配套", path))
	}
}

// fail 打印错误后以非零码退出，避免半成品签名进入发布流程。
func fail(err error) {
	fmt.Fprintln(os.Stderr, err)
	os.Exit(1)
}
