package main

import (
	"io"
	"net"
	"net/netip"
	"testing"

	"tailscale.com/ipn/ipnstate"
)

func TestRelayNamesThePeerThenPassesBytesBothWays(t *testing.T) {
	leo, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer leo.Close()
	front, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer front.Close()
	go func() {
		conn, err := front.Accept()
		if err == nil {
			relay(conn, leo.Addr().String(), "s3cret")
		}
	}()
	phone, err := net.Dial("tcp", front.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	defer phone.Close()
	_, _ = phone.Write([]byte("ping"))
	inside, err := leo.Accept()
	if err != nil {
		t.Fatal(err)
	}
	want := "s3cret 127.0.0.1\nping"
	got := make([]byte, len(want))
	if _, err := io.ReadFull(inside, got); err != nil || string(got) != want {
		t.Fatalf("leo got %q, %v", got, err)
	}
	_, _ = inside.Write([]byte("pong"))
	inside.Close()
	back, err := io.ReadAll(phone)
	if err != nil || string(back) != "pong" {
		t.Fatalf("phone got %q, %v", back, err)
	}
}

func TestDescribePicksWhatTheAppShows(t *testing.T) {
	running := &ipnstate.Status{BackendState: "Running", TailscaleIPs: []netip.Addr{netip.MustParseAddr("fd7a:115c:a1e0::1"), netip.MustParseAddr("100.101.2.3")}}
	for _, c := range []struct {
		status     *ipnstate.Status
		key, value string
	}{
		{running, "ready", "100.101.2.3"},
		{&ipnstate.Status{BackendState: "NeedsLogin", AuthURL: "https://login.tailscale.com/a/x"}, "login", "https://login.tailscale.com/a/x"},
		{&ipnstate.Status{BackendState: "NeedsMachineAuth"}, "wait", "Approve this device in the Tailscale admin console"},
		{&ipnstate.Status{BackendState: "Starting"}, "wait", "Connecting to your tailnet"},
	} {
		if key, value := describe(c.status); key != c.key || value != c.value {
			t.Errorf("%s: got %s %q", c.status.BackendState, key, value)
		}
	}
}
