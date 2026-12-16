// Package httpx is a shared HTTP client with tight timeouts, Retry-After
// parsing, and helpers that never echo response bodies containing tokens.
package httpx

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"
)

var Client = &http.Client{
	Timeout: 20 * time.Second,
	Transport: &http.Transport{
		Proxy:               http.ProxyFromEnvironment,
		MaxIdleConns:        12,
		IdleConnTimeout:     30 * time.Second,
		TLSHandshakeTimeout: 8 * time.Second,
		ForceAttemptHTTP2:   true,
	},
}

// StatusError is a non-2xx HTTP response. Code is the machine-readable OAuth
// or API error code when present; Body is a truncated, token-safe message.
type StatusError struct {
	Status     int
	Code       string
	Body       string
	RetryAfter time.Duration
}

func (e *StatusError) Error() string {
	switch {
	case e.Body != "" && e.Code != "" && !strings.Contains(strings.ToLower(e.Body), strings.ToLower(e.Code)):
		return fmt.Sprintf("HTTP %d (%s): %s", e.Status, e.Code, e.Body)
	case e.Body != "":
		return fmt.Sprintf("HTTP %d: %s", e.Status, e.Body)
	case e.Code != "":
		return fmt.Sprintf("HTTP %d: %s", e.Status, e.Code)
	default:
		return fmt.Sprintf("HTTP %d", e.Status)
	}
}

// IsTerminalOAuthGrant reports whether the error is an authoritative rejection
// of a refresh token or session (as opposed to rate limiting, server error, or
// transient network failure).
func (e *StatusError) IsTerminalOAuthGrant() bool {
	if e == nil || (e.Status != 400 && e.Status != 401 && e.Status != 403) {
		return false
	}
	code := strings.ToLower(strings.TrimSpace(e.Code))
	body := strings.ToLower(e.Body)
	switch code {
	case "invalid_grant", "refresh_token_expired", "refresh_token_reused",
		"refresh_token_invalidated", "invalid_token", "token_revoked",
		"account_deactivated", "account_suspended", "unauthorized_client":
		return true
	}
	for _, needle := range []string{
		"invalid_grant",
		"refresh token expired",
		"refresh token has expired",
		"refresh token is invalid",
		"refresh token was revoked",
		"refresh token has been revoked",
		"refresh token has already been used",
		"refresh_token_reused",
		"refresh_token_expired",
		"could not validate your refresh token",
		"please try signing in again",
		"session has been revoked",
		"account has been deactivated",
		"token has been expired or revoked",
	} {
		if strings.Contains(body, needle) {
			return true
		}
	}
	return false
}

// Do sends a JSON request and decodes a JSON response into out (if non-nil).
func Do(ctx context.Context, method, url string, headers map[string]string, body any, out any) error {
	var rdr io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return err
		}
		rdr = bytes.NewReader(b)
	}
	req, err := http.NewRequestWithContext(ctx, method, url, rdr)
	if err != nil {
		return err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	req.Header.Set("Accept", "application/json")
	for k, v := range headers {
		req.Header.Set(k, v)
	}
	resp, err := Client.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, 4<<20))
	if err != nil {
		return err
	}
	if resp.StatusCode < 200 || resp.StatusCode > 299 {
		code, snippet := parseErrorBody(data)
		return &StatusError{
			Status:     resp.StatusCode,
			Code:       code,
			Body:       snippet,
			RetryAfter: parseRetryAfter(resp.Header.Get("Retry-After")),
		}
	}
	if out == nil {
		return nil
	}
	return json.Unmarshal(data, out)
}

func parseRetryAfter(h string) time.Duration {
	h = strings.TrimSpace(h)
	if h == "" {
		return 0
	}
	if secs, err := strconv.Atoi(h); err == nil && secs > 0 {
		return time.Duration(secs) * time.Second
	}
	if t, err := http.ParseTime(h); err == nil {
		if d := time.Until(t); d > 0 {
			return d
		}
	}
	return 0
}

func parseErrorBody(data []byte) (code, snippet string) {
	var m map[string]any
	if json.Unmarshal(data, &m) == nil {
		if e, ok := m["error"].(string); ok {
			code = trim(e)
		} else if e, ok := m["error"].(map[string]any); ok {
			if c, ok := e["code"].(string); ok {
				code = trim(c)
			} else if t, ok := e["type"].(string); ok {
				code = trim(t)
			}
			if msg, ok := e["message"].(string); ok {
				return code, redactTokens(trim(msg))
			}
		}
		if c, ok := m["code"].(string); ok && code == "" {
			code = trim(c)
		}
		for _, k := range []string{"error_description", "message", "detail"} {
			if s, ok := m[k].(string); ok && strings.TrimSpace(s) != "" {
				return code, redactTokens(trim(s))
			}
		}
		return code, ""
	}
	return "", redactTokens(trim(string(data)))
}

func redactTokens(s string) string {
	// Never echo raw JWTs or long opaque bearer strings.
	fields := strings.Fields(s)
	for i, f := range fields {
		if len(f) > 64 && strings.Count(f, ".") >= 2 {
			fields[i] = "[redacted]"
		} else if strings.HasPrefix(f, "sk-ant-") || strings.HasPrefix(f, "rt_") || strings.HasPrefix(f, "ya29.") || strings.HasPrefix(f, "1//") {
			fields[i] = "[redacted]"
		}
	}
	return strings.Join(fields, " ")
}

func trim(s string) string {
	s = strings.TrimSpace(s)
	if len(s) > 220 {
		s = s[:220] + "…"
	}
	return s
}
