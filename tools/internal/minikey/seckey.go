// Package minikey 解析 minisign/rsign 私钥，并生成与公钥文件同格式的签名。
//
// 私钥文件是「untrusted comment 行 + base64 结构」的文本，结构共 158 字节：
// 算法标记、scrypt 参数与盐、密钥 id、64 字节 Ed25519 私钥、校验和。Tauri 的
// TAURI_SIGNING_PRIVATE_KEY 把整份文本再 base64 包一层，两种形态都接受。
//
// 本包只做解包、解密与签名，不生成新密钥：密钥必须沿用公钥文件对应的那一把，
// 否则已发布的应用无法验证新签名。
package minikey

import (
	"crypto/ed25519"
	"encoding/base64"
	"encoding/binary"
	"errors"
	"fmt"
	"os"
	"strings"

	"golang.org/x/crypto/scrypt"
)

// seckeyLen 是私钥二进制结构的长度，minisign 与 rsign 一致。
const seckeyLen = 158

// Secret 是解密后的私钥：8 字节密钥 id 与 64 字节 Ed25519 私钥。
type Secret struct {
	KeyID [8]byte  // 密钥 id，签名里要原样带上，验签方据此判断用的是哪把钥匙
	Key   [64]byte // Ed25519 私钥，前 32 字节 seed、后 32 字节公钥
}

// Private 返回可直接用于签名的 Ed25519 私钥。
func (s Secret) Private() ed25519.PrivateKey {
	return ed25519.PrivateKey(s.Key[:])
}

// Public 返回与私钥配套的公钥。
func (s Secret) Public() ed25519.PublicKey {
	return ed25519.PublicKey(s.Key[32:])
}

// pickParams 复刻 libsodium crypto_pwhash_scryptsalsa208sha256 从
// opslimit/memlimit 推导 scrypt 参数的规则；私钥文件里只存前两者。
//
// 返回 N 的 log2、块大小 r 与并行度 p；参数与 libsodium 完全一致才能解出
// 同一份明文，任一处不同都会解密失败。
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

// Load 读取并解密私钥文件；password 为空表示空密码。
//
// 文件可以是被 base64 包过一层的文本（Tauri 的签名 secret 就是这个形态），
// 也可以是原样的两行文本。密码不对或结构损坏时返回 error。
func Load(path, password string) (Secret, error) {
	var s Secret
	raw, err := os.ReadFile(path)
	if err != nil {
		return s, err
	}
	text := strings.TrimSpace(string(raw))
	if !strings.Contains(text, "untrusted comment") {
		decoded, decErr := base64.StdEncoding.DecodeString(text)
		if decErr != nil {
			return s, fmt.Errorf("%s 不是私钥文件: %w", path, decErr)
		}
		text = strings.TrimSpace(string(decoded))
	}
	lines := strings.Split(text, "\n")
	if len(lines) < 2 {
		return s, errors.New("私钥文件缺少 base64 行")
	}
	body, err := base64.StdEncoding.DecodeString(strings.TrimSpace(lines[1]))
	if err != nil {
		return s, fmt.Errorf("解码私钥失败: %w", err)
	}
	if len(body) != seckeyLen {
		return s, fmt.Errorf("私钥长度 %d，应为 %d", len(body), seckeyLen)
	}
	sigAlg := string(body[0:2])
	if sigAlg != "Ed" {
		return s, fmt.Errorf("不支持的签名算法 %q", sigAlg)
	}
	kdfAlg := string(body[2:4])
	salt := body[6:38]
	ops := binary.LittleEndian.Uint64(body[38:46])
	mem := binary.LittleEndian.Uint64(body[46:54])
	enc := body[54:]
	plain := make([]byte, len(enc))
	switch kdfAlg {
	case "\x00\x00":
		copy(plain, enc)
	case "Sc":
		nLog2, r, p := pickParams(ops, mem)
		stream, err := scrypt.Key([]byte(password), salt, 1<<nLog2, int(r), int(p), len(enc))
		if err != nil {
			return s, err
		}
		for i := range enc {
			plain[i] = enc[i] ^ stream[i]
		}
	default:
		return s, fmt.Errorf("不支持的密钥派生算法 %q", kdfAlg)
	}
	copy(s.KeyID[:], plain[0:8])
	copy(s.Key[:], plain[8:72])
	if !ed25519KeyMatches(s.Key[:]) {
		return s, errors.New("私钥与文件内公钥不符，密码可能不对")
	}
	return s, nil
}

// ed25519KeyMatches 检查 64 字节私钥里的 seed 与公钥是否成对。
func ed25519KeyMatches(key []byte) bool {
	priv := ed25519.NewKeyFromSeed(key[:32])
	return string(priv.Public().(ed25519.PublicKey)) == string(key[32:])
}
