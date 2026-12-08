// keyconv 把 Tauri 旧版更新用的 minisign（rsign）私钥转成 mygo 的密钥格式。
//
// 旧版 Forge 用 tauri-plugin-updater，公钥钉在 tauri.conf.json 的
// plugins.updater.pubkey（minisign 文本，base64 包了一层），私钥是
// rsign 加密格式。mygo 用的是裸 Ed25519：私钥文件是 base64(64 字节 sk)，
// 公钥是 base64(32 字节 pk)。两者底层是同一把 Ed25519 密钥，本工具只做
// 解包与换编码，不生成新密钥。
//
// 用法：
//
//	go run ./tools/keyconv -in forge.key -out <dir> [-password <密码>]
//
// -in 是 rsign/minisign 私钥文件（内容可以是原始文本，也可以是 base64 包过的文本）。
// 输出 <dir>/mygo-update.key 与 <dir>/mygo-update.pub，并打印公钥供 mygo.json 使用。
package main

import (
	"crypto/ed25519"
	"encoding/base64"
	"encoding/binary"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"golang.org/x/crypto/scrypt"
)

// minisignSeckey 是 rsign/minisign 私钥文件的二进制结构，共 158 字节。
type minisignSeckey struct {
	SigAlg   [2]byte  // 签名算法，固定 "Ed"
	KdfAlg   [2]byte  // 密钥派生算法，"Sc" 表示 scrypt 加密，"	" 表示明文
	ChkAlg   [2]byte  // 校验算法，固定 "B2"
	Salt     [32]byte // scrypt 盐
	Ops      uint64   // scrypt opslimit
	Mem      uint64   // scrypt memlimit
	Keynum   [8]byte  // 密钥 id，与公钥文件里的 keynum 对应
	Secret   [64]byte // Ed25519 私钥（前 32 字节 seed，后 32 字节公钥）
	Checksum [32]byte // 明文校验和，加密时随 keynum_sk 一起被掩码
}

// pickParams 复刻 libsodium crypto_pwhash_scryptsalsa208sha256 的
// opslimit/memlimit 到 scrypt 参数的推导；minisign 文件里只存前两者。
//
// 参数为 libsodium 的两个限制值，返回 N 的 log2、块大小 r 与并行度 p。
func pickParams(opslimit, memlimit uint64) (nLog2 uint32, r, p uint32) {
	if opslimit < 32768 {
		opslimit = 32768
	}
	r = 8
	if opslimit < memlimit/32 {
		p = 1
		maxN := opslimit / (uint64(r) * 4)
		for nLog2 = 1; nLog2 < 63; nLog2++ {
			if (uint64(1) << nLog2) > maxN/2 {
				break
			}
		}
	} else {
		maxN := memlimit / (uint64(r) * 128)
		for nLog2 = 1; nLog2 < 63; nLog2++ {
			if (uint64(1) << nLog2) > maxN/2 {
				break
			}
		}
		maxrp := (opslimit / 4) / (uint64(1) << nLog2)
		if maxrp > 0x3fffffff {
			maxrp = 0x3fffffff
		}
		p = uint32(maxrp) / r
	}
	return
}

// loadSeckey 读取并解码私钥文件，返回解析出的结构。
//
// 文件可能是原始文本（untrusted comment 行 + base64 行），也可能是整份被
// base64 再包一层的文本（Tauri 的 TAURI_SIGNING_PRIVATE_KEY 就是这个形态）。
func loadSeckey(path string, password string) (minisignSeckey, error) {
	var sk minisignSeckey
	raw, err := os.ReadFile(path)
	if err != nil {
		return sk, err
	}
	text := strings.TrimSpace(string(raw))
	if strings.HasPrefix(text, "dW50cnVzdGVk") || !strings.Contains(text, "untrusted comment") {
		if decoded, decErr := base64.StdEncoding.DecodeString(text); decErr == nil {
			text = strings.TrimSpace(string(decoded))
		}
	}
	lines := strings.Split(text, "\n")
	if len(lines) < 2 {
		return sk, fmt.Errorf("%s 不是 minisign 私钥格式", path)
	}
	body, err := base64.StdEncoding.DecodeString(strings.TrimSpace(lines[1]))
	if err != nil {
		return sk, fmt.Errorf("解码私钥行失败: %w", err)
	}
	if len(body) != 158 {
		return sk, fmt.Errorf("私钥长度 %d，应为 158", len(body))
	}
	copy(sk.SigAlg[:], body[0:2])
	copy(sk.KdfAlg[:], body[2:4])
	copy(sk.ChkAlg[:], body[4:6])
	copy(sk.Salt[:], body[6:38])
	sk.Ops = binary.LittleEndian.Uint64(body[38:46])
	sk.Mem = binary.LittleEndian.Uint64(body[46:54])
	enc := body[54:158]
	if sk.KdfAlg[0] == 0 && sk.KdfAlg[1] == 0 {
		copy(sk.Keynum[:], enc[0:8])
		copy(sk.Secret[:], enc[8:72])
		copy(sk.Checksum[:], enc[72:104])
		return sk, nil
	}
	if string(sk.KdfAlg[:]) != "Sc" {
		return sk, fmt.Errorf("不支持的密钥派生算法 %q", sk.KdfAlg)
	}
	nLog2, r, p := pickParams(sk.Ops, sk.Mem)
	stream, err := scrypt.Key([]byte(password), sk.Salt[:], 1<<nLog2, int(r), int(p), len(enc))
	if err != nil {
		return sk, err
	}
	plain := make([]byte, len(enc))
	for i := range enc {
		plain[i] = enc[i] ^ stream[i]
	}
	copy(sk.Keynum[:], plain[0:8])
	copy(sk.Secret[:], plain[8:72])
	copy(sk.Checksum[:], plain[72:104])
	return sk, nil
}

// 主流程：解密 -> 校验 seed 与文件内公钥一致 -> 写 mygo 密钥。
func main() {
	in := flag.String("in", "", "minisign/rsign 私钥文件路径")
	out := flag.String("out", "", "输出目录")
	password := flag.String("password", "", "私钥密码，留空表示空密码")
	flag.Parse()
	if *in == "" || *out == "" {
		flag.Usage()
		os.Exit(2)
	}
	sk, err := loadSeckey(*in, *password)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	priv := ed25519.NewKeyFromSeed(sk.Secret[0:32])
	pub := priv.Public().(ed25519.PublicKey)
	if string(pub) != string(sk.Secret[32:64]) {
		fmt.Fprintln(os.Stderr, "解密后的公钥与私钥文件内不符，密码可能不对")
		os.Exit(1)
	}
	if err := os.MkdirAll(*out, 0o700); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	keyPath := filepath.Join(*out, "mygo-update.key")
	pubPath := filepath.Join(*out, "mygo-update.pub")
	pubText := base64.StdEncoding.EncodeToString(pub)
	if err := os.WriteFile(keyPath, []byte(base64.StdEncoding.EncodeToString(priv)+"\n"), 0o600); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if err := os.WriteFile(pubPath, []byte(pubText+"\n"), 0o644); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Printf("keynum  %x\n", sk.Keynum)
	fmt.Printf("publicKey  %s\n", pubText)
	fmt.Printf("wrote %s and %s\n", keyPath, pubPath)
}
