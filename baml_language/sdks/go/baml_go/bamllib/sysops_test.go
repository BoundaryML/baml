package bamllib

import (
	"encoding/json"
	"net/http"
	"testing"
	"unsafe"
)

type stubRoundTripper struct{}

func (stubRoundTripper) RoundTrip(req *http.Request) (*http.Response, error) {
	return &http.Response{StatusCode: 200}, nil
}

func TestBuildSysopInitAndConfigSize(t *testing.T) {
	if got := unsafe.Sizeof(cConfig{}); got != 40 {
		t.Fatalf("sizeof(cConfig) = %d, want 40", got)
	}
	flags, mask, envJSON, err := buildSysopInit(&SysopsConfig{
		Env:  map[string]string{"KEY": "val"},
		HTTP: stubRoundTripper{},
		Policy: map[SysopKind]SysopPolicy{
			SysopFilesystem: SysopPolicyDenied,
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	if flags != sysopPolicySet {
		t.Fatalf("flags = %d, want %d", flags, sysopPolicySet)
	}
	getPol := func(k SysopKind) SysopPolicy {
		return SysopPolicy((mask >> (uint(k) * 2)) & 3)
	}
	if got := getPol(SysopEnv); got != SysopPolicyHost {
		t.Fatalf("Env policy = %d, want Host", got)
	}
	if got := getPol(SysopHTTP); got != SysopPolicyHost {
		t.Fatalf("HTTP policy = %d, want Host", got)
	}
	if got := getPol(SysopFilesystem); got != SysopPolicyDenied {
		t.Fatalf("Filesystem policy = %d, want Denied", got)
	}
	if got := getPol(SysopClock); got != SysopPolicyNative {
		t.Fatalf("Clock policy = %d, want Native", got)
	}
	var decoded map[string]string
	if err := json.Unmarshal(envJSON, &decoded); err != nil {
		t.Fatal(err)
	}
	if decoded["KEY"] != "val" {
		t.Fatalf("envJSON KEY = %q, want %q", decoded["KEY"], "val")
	}
}
