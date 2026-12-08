// keyconv 把 minisign（rsign）私钥转成应用更新用的裸 Ed25519 密钥文件。
//
// minisign 私钥是带 scrypt 加密的 158 字节结构，公钥是 base64 包一层的文本；
// 应用更新用裸 Ed25519：私钥文件是 base64(64 字节 sk)，公钥是 base64(32 字节 pk)。
// 两者底层是同一把密钥，本工具只做解包与换编码，不生成新密钥。
//
// 用法：
//
//	go run ./tools/keyconv -in forge.key -out <dir> -pub forge.key.pub [-password <密码>]
//
// 输出 <dir>/mygo-update.key 与 <dir>/mygo-update.pub；带 -pub 时先核对公钥与
// 私钥配套，再写文件。私钥内容应只放在 CI secret 与本机受限目录，绝不入库。
package main

import (
	"encoding/base64"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/chencn/forge/tools/internal/minikey"
)

// 主流程：解密私钥、核对公钥、写出两份密钥文件。
func main() {
	in := flag.String("in", "", "minisign/rsign 私钥文件路径")
	out := flag.String("out", "", "输出目录")
	pub := flag.String("pub", "", "公钥文件路径，用于核对与私钥配套")
	password := flag.String("password", "", "私钥密码，留空表示空密码")
	flag.Parse()
	if *in == "" || *out == "" {
		flag.Usage()
		os.Exit(2)
	}

	secret, err := minikey.Load(*in, *password)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if *pub != "" {
		if err := checkPub(*pub, secret); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
	}
	if err := os.MkdirAll(*out, 0o700); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	keyPath := filepath.Join(*out, "mygo-update.key")
	pubPath := filepath.Join(*out, "mygo-update.pub")
	pubText := base64.StdEncoding.EncodeToString(secret.Public())
	if err := os.WriteFile(keyPath, []byte(base64.StdEncoding.EncodeToString(secret.Private())+"\n"), 0o600); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if err := os.WriteFile(pubPath, []byte(pubText+"\n"), 0o644); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Printf("keyid      %x\n", secret.KeyID)
	fmt.Printf("publicKey  %s\n", pubText)
	fmt.Printf("wrote      %s, %s\n", keyPath, pubPath)
}

// checkPub 核对公钥文件与私钥是否同一把钥匙。
//
// 公钥文件是 minisign 格式（整份文本可被 base64 包一层），第二行第 10..42
// 字节是 32 字节公钥；对不上说明拿错了公钥或密码，直接报错不写文件。
func checkPub(path string, secret minikey.Secret) error {
	raw, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	text := strings.TrimSpace(string(raw))
	if !strings.Contains(text, "untrusted comment") {
		decoded, decErr := base64.StdEncoding.DecodeString(text)
		if decErr != nil {
			return fmt.Errorf("%s 不是公钥文件: %w", path, decErr)
		}
		text = strings.TrimSpace(string(decoded))
	}
	lines := strings.Split(text, "\n")
	if len(lines) < 2 {
		return fmt.Errorf("%s 缺少公钥行", path)
	}
	body, err := base64.StdEncoding.DecodeString(strings.TrimSpace(lines[1]))
	if err != nil || len(body) != 42 {
		return fmt.Errorf("%s 的公钥行无效", path)
	}
	if string(body[10:42]) != string(secret.Public()) {
		return fmt.Errorf("%s 的公钥与私钥不配套", path)
	}
	return nil
}
