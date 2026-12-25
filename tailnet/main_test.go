package main

import (
	"crypto/ecdh"
	"crypto/rand"
	"encoding/base64"
	"io"
	"net"
	"net/http"
	"net/netip"
	"strings"
	"testing"

	webpush "github.com/SherClockHolmes/webpush-go"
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
	withCert := &ipnstate.Status{
		BackendState: "Running",
		TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.101.2.3")},
		CertDomains:  []string{"leo-mac.tail1234.ts.net"},
	}
	msg := describeMap(withCert)
	if msg["ready"] != "100.101.2.3" || msg["https"] != "leo-mac.tail1234.ts.net" {
		t.Fatalf("expected https cert domain, got %#v", msg)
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
		Subscriber:   "https://leo-mac.tail1234.ts.net",
		Urgency:      "high",
		TTL:          60,
	}, client, true)
	if res.Status != 410 || res.Error != "" || res.ID != "job-1" {
		t.Fatalf("unexpected result: %#v", res)
	}
	if !strings.HasPrefix(seenAuth, "vapid t=") || seenEnc != "aes128gcm" || seenLen == 0 {
		t.Fatalf("unexpected headers: auth=%q enc=%q len=%d", seenAuth, seenEnc, seenLen)
	}
	blocked := sendPush(pushJob{ID: "bad", Endpoint: "https://example.com/hook"}, client, true)
	if blocked.Status != 0 || blocked.Error == "" {
		t.Fatalf("expected endpoint rejection, got %#v", blocked)
	}
}
