package remote

import (
	"os"
	"path/filepath"
	"testing"
)

func TestDiscoverHosts(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	sshDir := filepath.Join(home, ".ssh")
	confD := filepath.Join(sshDir, "config.d")
	_ = os.MkdirAll(confD, 0o700)

	mainCfg := `
Include config.d/*.conf
Host *
  ServerAliveInterval 60
Host atlantic prod-1
  HostName 10.0.0.5
  User caudals
Host *.internal
  User root
`
	subCfg := `
Host staging
  HostName staging.example.com
  User deploy
`
	_ = os.WriteFile(filepath.Join(sshDir, "config"), []byte(mainCfg), 0o600)
	_ = os.WriteFile(filepath.Join(confD, "extra.conf"), []byte(subCfg), 0o600)

	hosts := DiscoverHosts()
	if len(hosts) != 3 {
		t.Fatalf("got %d hosts: %+v", len(hosts), hosts)
	}
	if hosts[0].Alias != "atlantic" || hosts[0].User != "caudals" || hosts[0].HostName != "10.0.0.5" {
		t.Fatalf("hosts[0] = %+v", hosts[0])
	}
	if hosts[1].Alias != "prod-1" || hosts[2].Alias != "staging" || hosts[2].User != "deploy" {
		t.Fatalf("hosts = %+v", hosts)
	}
}
