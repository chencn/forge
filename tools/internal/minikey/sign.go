package minikey

// 本文件负责 minisign 签名文本的生成与校验。
//
// 签名覆盖 BLAKE2b-512 预哈希（算法标记 "ED"），再对「签名 || trusted comment」
// 做一次全局签名，与验签方（Rust minisign-verify、Go go-minisign）的算法一致。
// 生成的文本是 `.minisig` 的四行格式：两行注释夹着两个 base64 块。

import (
	"crypto/ed25519"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"os"
	"strings"

	"golang.org/x/crypto/blake2b"
)

const (
	// algPrehashed 表示签名对象是消息的 BLAKE2b-512 摘要。
	algPrehashed = "ED"
	// untrustedComment 是签名文件首行，验签方不会读取，只为与产线签名文件同形。
	untrustedComment = "untrusted comment: signature from tauri secret key"
	// trustedCommentPrefix 是第三行的固定前缀，验签方按它切出注释正文。
	trustedCommentPrefix = "trusted comment: "
)

// Signature 是一份 minisign 签名。
type Signature struct {
	Alg            [2]byte  // 签名算法标记，"ED" 表示预哈希
	KeyID          [8]byte  // 签名所用密钥的 id
	Sig            [64]byte // 对预哈希摘要的 Ed25519 签名
	TrustedComment string   // 参与全局签名的注释，例如 timestamp/file/version
	Global         [64]byte // 对「Sig || TrustedComment」的 Ed25519 签名
}

// SignFile 对文件内容做 BLAKE2b-512 预哈希后签名，返回 `.minisig` 文本。
//
// trustedComment 原样写进第三行并参与全局签名；验签方会从中读出文件与版本，
// 所以不能含换行。文件读不了时返回 error。
func (s Secret) SignFile(path, trustedComment string) (string, error) {
	digest, err := fileDigest(path)
	if err != nil {
		return "", err
	}
	priv := s.Private()
	var sig Signature
	copy(sig.Alg[:], algPrehashed)
	sig.KeyID = s.KeyID
	copy(sig.Sig[:], ed25519.Sign(priv, digest))
	sig.TrustedComment = trustedComment
	message := append(append([]byte{}, sig.Sig[:]...), trustedComment...)
	copy(sig.Global[:], ed25519.Sign(priv, message))
	return sig.Encode(), nil
}

// Encode 把签名序列化成四行文本。
func (sig Signature) Encode() string {
	var b strings.Builder
	b.WriteString(untrustedComment)
	b.WriteByte('\n')
	b.WriteString(base64.StdEncoding.EncodeToString(sig.payload()))
	b.WriteByte('\n')
	b.WriteString(trustedCommentPrefix)
	b.WriteString(sig.TrustedComment)
	b.WriteByte('\n')
	b.WriteString(base64.StdEncoding.EncodeToString(sig.Global[:]))
	return b.String()
}

// payload 返回第二行的二进制内容：算法标记、密钥 id 与签名本体。
func (sig Signature) payload() []byte {
	buf := make([]byte, 0, 2+8+64)
	buf = append(buf, sig.Alg[:]...)
	buf = append(buf, sig.KeyID[:]...)
	buf = append(buf, sig.Sig[:]...)
	return buf
}

// Decode 解析四行签名文本；行数、base64 或长度不对时返回 error。
func Decode(text string) (Signature, error) {
	var sig Signature
	lines := strings.Split(strings.TrimSpace(text), "\n")
	if len(lines) != 4 {
		return sig, fmt.Errorf("签名应为 4 行，实际 %d 行", len(lines))
	}
	body, err := base64.StdEncoding.DecodeString(strings.TrimSpace(lines[1]))
	if err != nil {
		return sig, fmt.Errorf("解码签名失败: %w", err)
	}
	if len(body) != 2+8+64 {
		return sig, fmt.Errorf("签名长度 %d，应为 74", len(body))
	}
	copy(sig.Alg[:], body[0:2])
	copy(sig.KeyID[:], body[2:10])
	copy(sig.Sig[:], body[10:74])
	if !strings.HasPrefix(lines[2], trustedCommentPrefix) {
		return sig, errors.New("缺少 trusted comment 行")
	}
	sig.TrustedComment = strings.TrimPrefix(lines[2], trustedCommentPrefix)
	global, err := base64.StdEncoding.DecodeString(strings.TrimSpace(lines[3]))
	if err != nil {
		return sig, fmt.Errorf("解码全局签名失败: %w", err)
	}
	if len(global) != 64 {
		return sig, fmt.Errorf("全局签名长度 %d，应为 64", len(global))
	}
	copy(sig.Global[:], global)
	return sig, nil
}

// VerifyFile 校验签名文本是否由 pub 对应的私钥对文件签出。
//
// 依次核对算法标记、预哈希签名与全局签名；任一不符返回 error，错误信息
// 指明是哪一步失败，便于区分「文件被改」与「注释被改」。
func VerifyFile(pub ed25519.PublicKey, path, sigText string) error {
	sig, err := Decode(sigText)
	if err != nil {
		return err
	}
	if string(sig.Alg[:]) != algPrehashed {
		return fmt.Errorf("签名算法 %q 不是预哈希", sig.Alg)
	}
	digest, err := fileDigest(path)
	if err != nil {
		return err
	}
	if !ed25519.Verify(pub, digest, sig.Sig[:]) {
		return errors.New("文件签名不匹配")
	}
	message := append(append([]byte{}, sig.Sig[:]...), sig.TrustedComment...)
	if !ed25519.Verify(pub, message, sig.Global[:]) {
		return errors.New("trusted comment 的全局签名不匹配")
	}
	return nil
}

// fileDigest 流式计算文件的 BLAKE2b-512 摘要，安装包再大也不会占满内存。
func fileDigest(path string) ([]byte, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	h, err := blake2b.New512(nil)
	if err != nil {
		return nil, err
	}
	if _, err := io.Copy(h, f); err != nil {
		return nil, err
	}
	return h.Sum(nil), nil
}
