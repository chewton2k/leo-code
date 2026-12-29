package main

import (
	"context"
	"crypto/ecdh"
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/netip"
	"strings"
	"testing"
	"time"

	webpush "github.com/SherClockHolmes/webpush-go"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tailcfg"
	"tailscale.com/types/key"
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
			relay(conn, leo.Addr().String(), "s3cret", func(context.Context, string) string { return "node-abc123" }, time.Minute)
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
	want := "s3cret 127.0.0.1 node-abc123\nping"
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

func TestSanitizeMachineID(t *testing.T) {
	for _, ok := range []string{"n123ABC", "node-1.2_3"} {
		if got := sanitizeMachineID(ok); got != ok {
			t.Errorf("%q -> %q", ok, got)
		}
	}
	for _, bad := range []string{"", "bad space", "bad\nline", strings.Repeat("a", 129), "a/b"} {
		if got := sanitizeMachineID(bad); got != "-" {
			t.Errorf("%q -> %q", bad, got)
		}
	}
}

func testStatus() *ipnstate.Status {
	return &ipnstate.Status{
		Self: &ipnstate.PeerStatus{
			DNSName:      "leo-self.tail.ts.net.",
			HostName:     "leo-self",
			TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.1")},
			Online:       true,
		},
		Peer: map[key.NodePublic]*ipnstate.PeerStatus{
			key.NewNode().Public(): {
				ID:           tailcfg.StableNodeID("nStudio"),
				DNSName:      "leo-mac-studio.tail.ts.net.",
				HostName:     "leo-mac-studio",
				TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.2")},
				Online:       true,
			},
			key.NewNode().Public(): {
				ID:           tailcfg.StableNodeID("nMini"),
				DNSName:      "leo-mac-mini.tail.ts.net.",
				HostName:     "leo-mac-mini",
				TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.3")},
				Online:       false,
			},
			key.NewNode().Public(): {
				DNSName:      "iphone.tail.ts.net.",
				HostName:     "iphone",
				TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.4")},
				Online:       true,
			},
		},
	}
}

func TestListLeoPeersReturnsNamesAndOnlineOnly(t *testing.T) {
	peers := listLeoPeers(testStatus())
	if len(peers) != 2 || peers[0].Name != "leo-mac-mini" || peers[0].Online || peers[1].Name != "leo-mac-studio" || !peers[1].Online {
		t.Fatalf("unexpected peers: %#v", peers)
	}
	raw, err := json.Marshal(peers)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(raw), "100.64") || strings.Contains(string(raw), "nStudio") {
		t.Fatalf("leaked extra fields: %s", raw)
	}
}

func TestResolvePeerDialEnforcesTailnetAndPort(t *testing.T) {
	st := testStatus()
	for _, ok := range []string{
		"leo-mac-studio",
		"leo-mac-studio:47433",
		"LEO-MAC-STUDIO.tail.ts.net.",
		"100.64.0.2",
		"100.64.0.2:47433",
	} {
		got, err := resolvePeerDial(st, ok)
		if err != nil || got != "100.64.0.2:47433" {
			t.Errorf("%q -> %q, %v", ok, got, err)
		}
	}
	for _, bad := range []string{
		"",
		"localhost",
		"127.0.0.1",
		"127.0.0.1:47433",
		"192.168.1.5:47433",
		"8.8.8.8:47433",
		"leo-self",
		"leo-mac-studio:22",
		"leo-mac-studio:443",
		"unknown-mac",
		"100.64.0.99",
		"leo-mac-studio\n",
	} {
		if got, err := resolvePeerDial(st, bad); err == nil {
			t.Errorf("%q expected error, got %q", bad, got)
		}
	}
}

func TestHandleDialRequiresSecretAndRelaysOnlyAllowedPeers(t *testing.T) {
	st := testStatus()
	statusFn := func(context.Context) (*ipnstate.Status, error) { return st, nil }
	echoServer, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer echoServer.Close()
	go func() {
		for {
			c, err := echoServer.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				buf := make([]byte, 4)
				if _, err := io.ReadFull(c, buf); err == nil {
					_, _ = c.Write(buf)
				}
			}()
		}
	}()
	dialFn := func(_ context.Context, addr string) (net.Conn, error) {
		if addr != "100.64.0.2:47433" {
			return nil, errors.New("offline")
		}
		return net.Dial("tcp", echoServer.Addr().String())
	}
	send := func(line string, payload string) string {
		client, server := net.Pipe()
		defer client.Close()
		_ = client.SetDeadline(time.Now().Add(2 * time.Second))
		go handleDial(server, "top-secret", statusFn, dialFn)
		_, _ = io.WriteString(client, line)
		if payload != "" {
			head := make([]byte, 3)
			if _, err := io.ReadFull(client, head); err != nil {
				return string(head)
			}
			if string(head) == "OK\n" {
				_, _ = io.WriteString(client, payload)
				rest, _ := io.ReadAll(client)
				return "OK\n" + string(rest)
			}
			rest, _ := io.ReadAll(client)
			return string(head) + string(rest)
		}
		out, _ := io.ReadAll(client)
		return string(out)
	}

	if got := send("PEERS\n", ""); got != "" {
		t.Fatalf("missing secret got %q", got)
	}
	if got := send("wrong PEERS\n", ""); got != "" {
		t.Fatalf("wrong secret got %q", got)
	}
	if got := send("wrong DIAL leo-mac-studio:47433\n", ""); got != "" {
		t.Fatalf("wrong secret dial got %q", got)
	}
	if got := send("top-secret DIAL leo-mac-studio:22\n", ""); got != "ERR forbidden\n" {
		t.Fatalf("bad port got %q", got)
	}
	if got := send("top-secret DIAL 127.0.0.1:47433\n", ""); got != "ERR forbidden\n" {
		t.Fatalf("loopback got %q", got)
	}
	if got := send("top-secret DIAL leo-mac-mini:47433\n", ""); got != "ERR offline\n" {
		t.Fatalf("offline got %q", got)
	}
	peersReply := send("top-secret PEERS\n", "")
	if !strings.HasPrefix(peersReply, "OK\n") || !strings.Contains(peersReply, "leo-mac-studio") {
		t.Fatalf("peers reply %q", peersReply)
	}
	if got := send("top-secret DIAL leo-mac-studio:47433\n", "ping"); got != "OK\nping" {
		t.Fatalf("dial relay got %q", got)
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
		if got := describe(c.status); len(got) != 1 || got[c.key] != c.value {
			t.Errorf("%s: got %v", c.status.BackendState, got)
		}
	}
	running.CertDomains = []string{"leo-mac.tail1234.ts.net"}
	if got := describe(running); got["ready"] != "100.101.2.3" || got["https"] != "leo-mac.tail1234.ts.net" {
		t.Fatalf("expected the certificate domain, got %v", got)
	}
}

func TestValidPushEndpoint(t *testing.T) {
	for _, ok := range []string{
		"https://web.push.apple.com/QAbc123",
		"https://sg-in-f188.push.apple.com/test",
		"https://fcm.googleapis.com/fcm/send/abc",
		"https://updates.push.services.mozilla.com/wpush/v2/abc",
		"https://wns2-bl2p.notify.windows.com/w/?token=abc",
		"https://fcm.googleapis.com:443/fcm/send/abc",
	} {
		if !validPushEndpoint(ok) {
			t.Errorf("expected allowed: %s", ok)
		}
	}
	for _, bad := range []string{
		"",
		"http://fcm.googleapis.com/fcm/send/abc",
		"https://user:pass@fcm.googleapis.com/fcm/send/abc",
		"https://fcm.googleapis.com:8443/fcm/send/abc",
		"https://fcm.googleapis.com.evil.com/x",
		"https://evil-fcm.googleapis.com/x",
		"https://127.0.0.1/x",
		"https://localhost/x",
		"https://push.apple.com/x",
		"https://.notify.windows.com/x",
		"https://fcm.googleapis.com./x",
		"https://fcm.googleapis.com/has space",
	} {
		if validPushEndpoint(bad) {
			t.Errorf("expected rejected: %s", bad)
		}
	}
}

type fakeTransport struct {
	fn func(*http.Request) (*http.Response, error)
}

func (f fakeTransport) Do(req *http.Request) (*http.Response, error) {
	return f.fn(req)
}

func TestSendPushEncryptsAndReportsStatus(t *testing.T) {
	priv, pub, err := webpush.GenerateVAPIDKeys()
	if err != nil {
		t.Fatal(err)
	}
	clientKey, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	authBytes := make([]byte, 16)
	_, _ = rand.Read(authBytes)
	var seenAuth, seenEnc string
	var seenLen int
	client := fakeTransport{fn: func(req *http.Request) (*http.Response, error) {
		seenAuth = req.Header.Get("Authorization")
		seenEnc = req.Header.Get("Content-Encoding")
		body, _ := io.ReadAll(req.Body)
		seenLen = len(body)
		return &http.Response{StatusCode: 410, Body: io.NopCloser(strings.NewReader(""))}, nil
	}}
	res := sendPush(pushJob{
		ID:           "job-1",
		Endpoint:     "https://web.push.apple.com/test",
		P256dh:       base64.RawURLEncoding.EncodeToString(clientKey.PublicKey().Bytes()),
		Auth:         base64.RawURLEncoding.EncodeToString(authBytes),
		Payload:      `{"kind":"approval","title":"Test","body":"hi","thread":"t1"}`,
		VapidPublic:  pub,
		VapidPrivate: priv,
		Urgency:      "high",
		TTL:          60,
	}, client)
	if res.Status != 410 || res.ID != "job-1" {
		t.Fatalf("unexpected result: %#v", res)
	}
	if !strings.HasPrefix(seenAuth, "vapid t=") || seenEnc != "aes128gcm" || seenLen == 0 {
		t.Fatalf("unexpected headers: auth=%q enc=%q len=%d", seenAuth, seenEnc, seenLen)
	}
	seenLen = 0
	blocked := sendPush(pushJob{ID: "bad", Endpoint: "https://example.com/hook"}, client)
	if blocked.Status != 0 || seenLen != 0 {
		t.Fatalf("expected endpoint rejection, got %#v", blocked)
	}
}

func TestPeerNamesCannotBeTakenByAnotherMachine(t *testing.T) {
	st := testStatus()
	for _, imposter := range []struct{ dns, host, ip string }{
		{"box.tail.ts.net.", "leo-mac-studio", "100.64.0.66"},
		{"leo-mac-studio.other.ts.net.", "leo-mac-studio", "100.64.0.77"},
		{"", "leo-mac-studio", "100.64.0.88"},
	} {
		st.Peer[key.NewNode().Public()] = &ipnstate.PeerStatus{
			DNSName:      imposter.dns,
			HostName:     imposter.host,
			TailscaleIPs: []netip.Addr{netip.MustParseAddr(imposter.ip)},
			Online:       true,
		}
	}
	for range 50 {
		got, err := resolvePeerDial(st, "leo-mac-studio")
		if err != nil || got != "100.64.0.2:47433" {
			t.Fatalf("leo-mac-studio -> %q, %v", got, err)
		}
	}
	if peers := listLeoPeers(st); len(peers) != 2 {
		t.Fatalf("unexpected peers: %#v", peers)
	}
}
