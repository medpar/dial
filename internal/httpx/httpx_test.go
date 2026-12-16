package httpx

import (
	"strings"
	"testing"
)

func TestIsTerminalOAuthGrant(t *testing.T) {
	cases := []struct {
		err  *StatusError
		want bool
	}{
		{&StatusError{Status: 400, Code: "invalid_grant", Body: "Refresh token expired"}, true},
		{&StatusError{Status: 401, Body: "Could not validate your refresh token. Please try signing in again."}, true},
		{&StatusError{Status: 400, Code: "refresh_token_reused"}, true},
		{&StatusError{Status: 429, Body: "Rate limit exceeded"}, false},
		{&StatusError{Status: 500, Body: "Internal server error"}, false},
		{&StatusError{Status: 503, Body: "Service unavailable"}, false},
		{&StatusError{Status: 401, Body: "temporary auth backend hiccup"}, false},
	}
	for _, tc := range cases {
		if got := tc.err.IsTerminalOAuthGrant(); got != tc.want {
			t.Errorf("%+v: got %v, want %v", tc.err, got, tc.want)
		}
	}
}

func TestRedactTokens(t *testing.T) {
	jwt := "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwMTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMjM0NSJ9.sig1234567890"
	got := redactTokens("bad token " + jwt + " and sk-ant-secret123")
	if strings.Contains(got, "eyJ") || strings.Contains(got, "sk-ant-") {
		t.Fatalf("token leaked: %q", got)
	}
}
