package minikey

import (
	"crypto/ed25519"
	"os"
	"path/filepath"
	"testing"
)

// TestSignAndVerify 验证签名文本能被同一把公钥验过，且 trusted comment 原样保留。
func TestSignAndVerify(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	var s Secret
	copy(s.Key[:], priv)
	if string(s.Public()) != string(pub) {
		t.Fatal("公钥推导不一致")
	}
	file := filepath.Join(t.TempDir(), "setup.exe")
	if err := os.WriteFile(file, []byte("installer bytes"), 0o644); err != nil {
		t.Fatal(err)
	}
	comment := "timestamp:1700000000\tfile:setup.exe\tversion:2.0.0"
	text, err := s.SignFile(file, comment)
	if err != nil {
		t.Fatal(err)
	}
	if err := VerifyFile(pub, file, text); err != nil {
		t.Fatal(err)
	}
	sig, err := Decode(text)
	if err != nil {
		t.Fatal(err)
	}
	if string(sig.Alg[:]) != algPrehashed {
		t.Fatalf("算法标记 = %q，应为 %q", sig.Alg, algPrehashed)
	}
	if sig.TrustedComment != comment {
		t.Fatalf("trusted comment = %q，应为 %q", sig.TrustedComment, comment)
	}
}

// TestVerifyRejectsTampering 验证文件或注释被改过时验签必须失败。
//
// 注释参与全局签名，改一个字节也要被拒，否则攻击者可以改写清单里的版本号。
func TestVerifyRejectsTampering(t *testing.T) {
	pub, priv, err := ed25519.GenerateKey(nil)
	if err != nil {
		t.Fatal(err)
	}
	var s Secret
	copy(s.Key[:], priv)
	file := filepath.Join(t.TempDir(), "setup.exe")
	if err := os.WriteFile(file, []byte("installer bytes"), 0o644); err != nil {
		t.Fatal(err)
	}
	text, err := s.SignFile(file, "timestamp:1\tfile:setup.exe\tversion:1.0.0")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(file, []byte("installer bytes!"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := VerifyFile(pub, file, text); err == nil {
		t.Fatal("文件被改后仍然验签通过")
	}
	tampered := text[:len(text)-1] + string(text[len(text)-1]^0x01)
	if err := VerifyFile(pub, file, tampered); err == nil {
		t.Fatal("签名被改后仍然验签通过")
	}
}

// TestDecodeRejectsShortInput 验证行数不足时直接报错，不做猜测。
func TestDecodeRejectsShortInput(t *testing.T) {
	if _, err := Decode("untrusted comment: x\nAAAA"); err == nil {
		t.Fatal("两行输入不应被接受")
	}
}
