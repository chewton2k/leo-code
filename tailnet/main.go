package main

import (
	"bufio"
	"context"
	"crypto/tls"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"strings"
	"sync"
	"time"

	webpush "github.com/SherClockHolmes/webpush-go"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tsnet"
)

const (
	maxPushEndpoint = 2048
	maxCommandBytes = 64 * 1024
	pushWorkers     = 8
	pushTimeout     = 15 * time.Second
)

var (
	stdoutMu sync.Mutex
	pushHTTP = &http.Client{
		Timeout: pushTimeout,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}
)

type command struct {
	VapidGen bool     `json:"vapid_gen,omitempty"`
	Push     *pushJob `json:"push,omitempty"`
}

type pushJob struct {
	ID           string `json:"id"`
	Endpoint     string `json:"endpoint"`
	P256dh       string `json:"p256dh"`
	Auth         string `json:"auth"`
	Payload      string `json:"payload"`
	VapidPublic  string `json:"vapidPublic"`
	VapidPrivate string `json:"vapidPrivate"`
	Subscriber   string `json:"subscriber"`
	Urgency      string `json:"urgency"`
	TTL          int    `json:"ttl"`
}

type pushResult struct {
	ID     string `json:"id"`
	Status int    `json:"status"`
	Error  string `json:"error,omitempty"`
}

func main() {
	if len(os.Args) != 5 {
		fmt.Fprintln(os.Stderr, "usage: leo-tailnet STATE_DIR HOSTNAME PORT LEO_ADDRESS")
		os.Exit(2)
	}
	state, name, port, leo := os.Args[1], os.Args[2], os.Args[3], os.Args[4]
	input := bufio.NewReader(os.Stdin)
	line, err := input.ReadString('\n')
	check(err)
	secret := strings.TrimSpace(line)
	go readCommands(input, pushHTTP)
	quiet := func(string, ...any) {}
	server := &tsnet.Server{Dir: state, Hostname: name, Logf: quiet, UserLogf: quiet}
	listener, err := server.Listen("tcp", ":"+port)
	check(err)
	client, err := server.LocalClient()
	check(err)
	slots := make(chan struct{}, 32)
	var tlsMu sync.Mutex
	tlsStarted := false
	tlsRetryAt := time.Time{}
	startTLS := func() {
		tlsMu.Lock()
		if tlsStarted || time.Now().Before(tlsRetryAt) {
			tlsMu.Unlock()
			return
		}
		tlsRetryAt = time.Now().Add(30 * time.Second)
		tlsMu.Unlock()
		raw, err := server.Listen("tcp", ":443")
		if err != nil {
			return
		}
		tlsMu.Lock()
		tlsStarted = true
		tlsMu.Unlock()
		wrapped := tls.NewListener(raw, &tls.Config{GetCertificate: client.GetCertificate})
		go serve(wrapped, leo, secret, slots, false)
	}
	go watch(
		func() (*ipnstate.Status, error) { return client.StatusWithoutPeers(context.Background()) },
		func() { _ = client.StartLoginInteractive(context.Background()) },
		startTLS,
	)
	serve(listener, leo, secret, slots, true)
}

func serve(listener net.Listener, leo, secret string, slots chan struct{}, fatal bool) {
	for {
		phone, err := listener.Accept()
		if err != nil {
			if fatal {
				check(err)
			}
			return
		}
		select {
		case slots <- struct{}{}:
			go func() {
				relay(phone, leo, secret)
				<-slots
			}()
		default:
			_ = phone.Close()
		}
	}
}

func emit(v any) {
	stdoutMu.Lock()
	defer stdoutMu.Unlock()
	_ = json.NewEncoder(os.Stdout).Encode(v)
}

func say(key, value string) {
	emit(map[string]string{key: value})
}

func check(err error) {
	if err != nil {
		say("error", err.Error())
		os.Exit(1)
	}
}

func readCommands(input *bufio.Reader, httpClient webpush.HTTPClient) {
	scanner := bufio.NewScanner(input)
	scanner.Buffer(make([]byte, 4096), maxCommandBytes)
	workers := make(chan struct{}, pushWorkers)
	for scanner.Scan() {
		raw := strings.TrimSpace(scanner.Text())
		if raw == "" {
			continue
		}
		var cmd command
		if err := json.Unmarshal([]byte(raw), &cmd); err != nil {
			continue
		}
		if cmd.VapidGen {
			priv, pub, err := webpush.GenerateVAPIDKeys()
			if err != nil {
				emit(map[string]any{"vapid_error": err.Error()})
			} else {
				emit(map[string]any{"vapid": map[string]string{"public": pub, "private": priv}})
			}
		}
		if cmd.Push != nil {
			job := *cmd.Push
			select {
			case workers <- struct{}{}:
				go func() {
					defer func() { <-workers }()
					res := sendPush(job, httpClient, true)
					emit(map[string]any{"push_result": res})
				}()
			default:
				emit(map[string]any{"push_result": pushResult{ID: job.ID, Status: 0, Error: "push queue full"}})
			}
		}
	}
	os.Exit(0)
}

func sendPush(job pushJob, httpClient webpush.HTTPClient, checkHost bool) pushResult {
	if checkHost && !validPushEndpoint(job.Endpoint) {
		return pushResult{ID: job.ID, Status: 0, Error: "disallowed push endpoint"}
	}
	sub := &webpush.Subscription{
		Endpoint: job.Endpoint,
		Keys: webpush.Keys{
			P256dh: job.P256dh,
			Auth:   job.Auth,
		},
	}
	subscriber := strings.TrimSpace(job.Subscriber)
	if subscriber == "" {
		subscriber = "notifications@leocode.app"
	}
	ttl := job.TTL
	if ttl <= 0 {
		ttl = 86400
	}
	urgency := webpush.Urgency(job.Urgency)
	if urgency == "" {
		urgency = webpush.UrgencyNormal
	}
	ctx, cancel := context.WithTimeout(context.Background(), pushTimeout)
	defer cancel()
	resp, err := webpush.SendNotificationWithContext(ctx, []byte(job.Payload), sub, &webpush.Options{
		HTTPClient:      httpClient,
		Subscriber:      subscriber,
		VAPIDPublicKey:  job.VapidPublic,
		VAPIDPrivateKey: job.VapidPrivate,
		TTL:             ttl,
		Urgency:         urgency,
	})
	if err != nil {
		return pushResult{ID: job.ID, Status: 0, Error: err.Error()}
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	return pushResult{ID: job.ID, Status: resp.StatusCode}
}

func validPushEndpoint(raw string) bool {
	if raw == "" || len(raw) > maxPushEndpoint {
		return false
	}
	for _, r := range raw {
		if r <= ' ' || r == 0x7f {
			return false
		}
	}
	u, err := url.Parse(raw)
	if err != nil || !strings.EqualFold(u.Scheme, "https") || u.User != nil || u.Opaque != "" {
		return false
	}
	if port := u.Port(); port != "" && port != "443" {
		return false
	}
	host := strings.ToLower(u.Hostname())
	if host == "" || strings.HasSuffix(host, ".") || net.ParseIP(host) != nil {
		return false
	}
	return host == "web.push.apple.com" ||
		strings.HasSuffix(host, ".push.apple.com") && len(host) > len(".push.apple.com") ||
		host == "fcm.googleapis.com" ||
		host == "updates.push.services.mozilla.com" ||
		strings.HasSuffix(host, ".push.services.mozilla.com") && len(host) > len(".push.services.mozilla.com") ||
		strings.HasSuffix(host, ".notify.windows.com") && len(host) > len(".notify.windows.com")
}

func watch(status func() (*ipnstate.Status, error), login func(), startTLS func()) {
	last := ""
	asked := time.Now()
	for ; ; time.Sleep(time.Second) {
		current, err := status()
		if err != nil {
			continue
		}
		if current.BackendState == "NeedsLogin" && current.AuthURL == "" && time.Since(asked) > 30*time.Second {
			asked = time.Now()
			login()
		}
		msg := describeMap(current)
		if msg["https"] != "" && startTLS != nil {
			go startTLS()
		}
		encoded, _ := json.Marshal(msg)
		if string(encoded) != last {
			emit(msg)
			last = string(encoded)
		}
	}
}

func describe(status *ipnstate.Status) (string, string) {
	msg := describeMap(status)
	for k, v := range msg {
		if k != "https" {
			return k, v
		}
	}
	return "wait", "Connecting to your tailnet"
}

func describeMap(status *ipnstate.Status) map[string]string {
	if status.BackendState == "Running" {
		for _, address := range status.TailscaleIPs {
			if address.Is4() {
				out := map[string]string{"ready": address.String()}
				if len(status.CertDomains) > 0 && status.CertDomains[0] != "" {
					out["https"] = status.CertDomains[0]
				}
				return out
			}
		}
	}
	if status.BackendState == "NeedsMachineAuth" {
		return map[string]string{"wait": "Approve this device in the Tailscale admin console"}
	}
	if status.AuthURL != "" {
		return map[string]string{"login": status.AuthURL}
	}
	return map[string]string{"wait": "Connecting to your tailnet"}
}

func relay(phone net.Conn, leo, secret string) {
	defer phone.Close()
	_ = phone.SetDeadline(time.Now().Add(time.Minute))
	peer, _, err := net.SplitHostPort(phone.RemoteAddr().String())
	if err != nil {
		return
	}
	local, err := net.DialTimeout("tcp", leo, 5*time.Second)
	if err != nil {
		return
	}
	defer local.Close()
	if _, err := fmt.Fprintf(local, "%s %s\n", secret, peer); err != nil {
		return
	}
	go func() {
		_, _ = io.Copy(local, phone)
		if half, ok := local.(*net.TCPConn); ok {
			_ = half.CloseWrite()
		}
	}()
	_, _ = io.Copy(phone, local)
}
