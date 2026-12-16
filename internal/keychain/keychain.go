// Package keychain reads and writes OS keyring entries through the system's
// own CLI tools (/usr/bin/security on macOS, secret-tool on Linux). Using
// /usr/bin/security matches Claude Code and go-keyring (used by agy), so
// updated items keep their ACL and never trigger permission prompts. Secrets
// are passed over stdin whenever possible and verified via read-back.
package keychain

import (
	"bytes"
	"context"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"regexp"
	"runtime"
	"strings"
	"time"
)

var (
	ErrNotFound    = errors.New("keychain item not found")
	ErrUnavailable = errors.New("keychain unavailable")
)

const (
	securityBin = "/usr/bin/security"
	cmdTimeout  = 12 * time.Second
)

var (
	hexDetailRe  = regexp.MustCompile(`(?m)^password: 0x([0-9A-Fa-f]+)(?: |$)`)
	textDetailRe = regexp.MustCompile(`(?m)^password: "([^\n]*)"$`)
)

// Available reports whether the macOS login keychain can be used.
func Available() bool { return runtime.GOOS == "darwin" }

// SecretToolAvailable reports whether Linux Secret Service (secret-tool) can be used.
func SecretToolAvailable() bool {
	if runtime.GOOS != "linux" || os.Getenv("DBUS_SESSION_BUS_ADDRESS") == "" {
		return false
	}
	_, err := exec.LookPath("secret-tool")
	return err == nil
}

// Get returns the password bytes of the macOS generic password (service, account).
// An empty account matches any account for that service.
func Get(service, account string) ([]byte, error) {
	if !Available() {
		return nil, ErrUnavailable
	}
	args := []string{"find-generic-password", "-s", service}
	if account != "" {
		args = append(args, "-a", account)
	}
	args = append(args, "-w")
	stdout, stderr, err := runCmd(securityBin, args, nil)
	if err != nil {
		if strings.Contains(stderr, "could not be found") || exitCode(err) == 44 {
			return nil, ErrNotFound
		}
		return nil, fmt.Errorf("security find-generic-password %q: %s", service, strings.TrimSpace(stderr))
	}
	data := bytes.TrimRight(stdout, "\n")
	// security -w prints binary payloads as lowercase hex with no 0x prefix,
	// which is ambiguous with a literal ASCII hex string. Disambiguate with -g.
	if len(data) > 0 && data[0] != '{' && isHex(data) {
		if dec, ok := disambiguateHex(service, account, data); ok {
			return dec, nil
		}
		if dec, err := hex.DecodeString(string(data)); err == nil {
			return dec, nil
		}
	}
	return data, nil
}

func disambiguateHex(service, account string, raw []byte) ([]byte, bool) {
	args := []string{"find-generic-password", "-g", "-s", service}
	if account != "" {
		args = append(args, "-a", account)
	}
	_, stderr, err := runCmd(securityBin, args, nil)
	if err != nil {
		return nil, false
	}
	if m := hexDetailRe.FindStringSubmatch(stderr); m != nil {
		if dec, err := hex.DecodeString(m[1]); err == nil {
			return dec, true
		}
	}
	if m := textDetailRe.FindStringSubmatch(stderr); m != nil {
		return []byte(m[1]), true
	}
	return raw, false
}

// Set creates or updates (service, account) in place (-U) with data.
// Prefers `security -i` on stdin (4 KiB line limit): hex (-X) first, then
// quoted printable ASCII (-w) if hex exceeds 4 KiB, falling back to argv only
// for very large payloads. Verifies the stored bytes via read-back.
func Set(service, account string, data []byte) error {
	if !Available() {
		return ErrUnavailable
	}
	hexData := hex.EncodeToString(data)
	prefix := fmt.Sprintf("add-generic-password -U -a %s -s %s", quote(account), quote(service))
	hexLine := prefix + " -X " + hexData + "\n"
	var runErr error
	switch {
	case len(hexLine) < 4000:
		_, _, runErr = runCmd(securityBin, []string{"-i"}, []byte(hexLine))
	case isPrintableASCII(data):
		textLine := prefix + " -w " + quote(string(data)) + "\n"
		if len(textLine) < 4000 {
			_, _, runErr = runCmd(securityBin, []string{"-i"}, []byte(textLine))
		} else {
			_, _, runErr = runCmd(securityBin, []string{"add-generic-password", "-U", "-a", account, "-s", service, "-X", hexData}, nil)
		}
	default:
		_, _, runErr = runCmd(securityBin, []string{"add-generic-password", "-U", "-a", account, "-s", service, "-X", hexData}, nil)
	}
	got, err := Get(service, account)
	if err == nil && bytes.Equal(got, data) {
		return nil
	}
	code := ""
	if c := exitCode(runErr); c != 0 {
		code = fmt.Sprintf(" (exit %d)", c)
	}
	return fmt.Errorf("keychain write to %q did not persist%s; unlock the login keychain and retry", service, code)
}

// Delete removes (service, account). Missing items are not an error.
func Delete(service, account string) error {
	if !Available() {
		return nil
	}
	args := []string{"delete-generic-password", "-s", service}
	if account != "" {
		args = append(args, "-a", account)
	}
	_, stderr, err := runCmd(securityBin, args, nil)
	if err != nil && !strings.Contains(stderr, "could not be found") && exitCode(err) != 44 {
		return fmt.Errorf("security delete-generic-password %q: %s", service, strings.TrimSpace(stderr))
	}
	return nil
}

// LinuxGet reads a Secret Service entry via secret-tool.
func LinuxGet(service, username string) ([]byte, error) {
	if !SecretToolAvailable() {
		return nil, ErrUnavailable
	}
	out, stderr, err := runCmd("secret-tool", []string{"lookup", "service", service, "username", username}, nil)
	if err != nil {
		if exitCode(err) == 1 && strings.TrimSpace(stderr) == "" && len(out) == 0 {
			return nil, ErrNotFound
		}
		return nil, fmt.Errorf("secret-tool lookup %s/%s: %s", service, username, strings.TrimSpace(stderr))
	}
	return bytes.TrimRight(out, "\n"), nil
}

// LinuxSet writes a Secret Service entry via secret-tool (reading secret from stdin).
func LinuxSet(service, username, label string, data []byte) error {
	if !SecretToolAvailable() {
		return ErrUnavailable
	}
	if label == "" {
		label = service + ":" + username
	}
	_, stderr, err := runCmd("secret-tool", []string{"store", "--label=" + label, "service", service, "username", username}, data)
	if err != nil {
		return fmt.Errorf("secret-tool store %s/%s: %s", service, username, strings.TrimSpace(stderr))
	}
	return nil
}

func runCmd(bin string, args []string, stdin []byte) ([]byte, string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), cmdTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, args...)
	if stdin != nil {
		cmd.Stdin = bytes.NewReader(stdin)
	}
	var out, errb bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errb
	err := cmd.Run()
	if ctx.Err() == context.DeadlineExceeded {
		return out.Bytes(), "timed out waiting for keychain", ctx.Err()
	}
	return out.Bytes(), errb.String(), err
}

func exitCode(err error) int {
	var ee *exec.ExitError
	if errors.As(err, &ee) {
		return ee.ExitCode()
	}
	return 0
}

func quote(s string) string {
	return `"` + strings.NewReplacer(`\`, `\\`, `"`, `\"`).Replace(s) + `"`
}

func isPrintableASCII(b []byte) bool {
	for _, c := range b {
		if c < 32 || c > 126 {
			return false
		}
	}
	return true
}

func isHex(b []byte) bool {
	if len(b)%2 != 0 {
		return false
	}
	for _, c := range b {
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F')) {
			return false
		}
	}
	return true
}
