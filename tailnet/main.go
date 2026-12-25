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
	pushContact     = "leo-push@example.com"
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
	Urgency      string `json:"urgency"`
	TTL          int    `json:"ttl"`
}

type pushResult struct {
	ID     string `json:"id"`
	Status int    `json:"status"`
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
	secured := false
	secure := func() bool {
		if !secured {
			encrypted, err := server.ListenTLS("tcp", ":443")
			if err != nil {
				return false
			}
			secured = true
			go func() { _ = serve(encrypted, leo, secret, slots) }()
		}
		return true
	}
	go watch(
		func() (*ipnstate.Status, error) { return client.StatusWithoutPeers(context.Background()) },
		func() { _ = client.StartLoginInteractive(context.Background()) },
		secure,
	)
	check(serve(listener, leo, secret, slots))
}

func serve(listener net.Listener, leo, secret string, slots chan struct{}) error {
	for {
		phone, err := listener.Accept()
		if err != nil {
			return err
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

func readCommands(input io.Reader, client webpush.HTTPClient) {
	scanner := bufio.NewScanner(input)
	scanner.Buffer(make([]byte, 4096), maxCommandBytes)
	workers := make(chan struct{}, pushWorkers)
	for scanner.Scan() {
		var cmd command
		if json.Unmarshal(scanner.Bytes(), &cmd) != nil {
			continue
		}
		if cmd.VapidGen {
			if private, public, err := webpush.GenerateVAPIDKeys(); err == nil {
				emit(map[string]any{"vapid": map[string]string{"public": public, "private": private}})
			}
		}
		if job := cmd.Push; job != nil {
			go func() {
				workers <- struct{}{}
				defer func() { <-workers }()
				emit(map[string]any{"push_result": sendPush(*job, client)})
			}()
		}
	}
	os.Exit(0)
}

func sendPush(job pushJob, client webpush.HTTPClient) pushResult {
	failed := pushResult{ID: job.ID}
	if !validPushEndpoint(job.Endpoint) {
		return failed
	}
	ctx, cancel := context.WithTimeout(context.Background(), pushTimeout)
	defer cancel()
	subscription := &webpush.Subscription{Endpoint: job.Endpoint, Keys: webpush.Keys{P256dh: job.P256dh, Auth: job.Auth}}
	resp, err := webpush.SendNotificationWithContext(ctx, []byte(job.Payload), subscription, &webpush.Options{
		HTTPClient:      client,
		Subscriber:      pushContact,
		VAPIDPublicKey:  job.VapidPublic,
		VAPIDPrivateKey: job.VapidPrivate,
		TTL:             job.TTL,
		Urgency:         webpush.Urgency(job.Urgency),
	})
	if err != nil {
		return failed
	}
	defer resp.Body.Close()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	return pushResult{ID: job.ID, Status: resp.StatusCode}
}

func validPushEndpoint(raw string) bool {
	if strings.IndexFunc(raw, func(r rune) bool { return r <= ' ' || r >= 0x7f }) >= 0 {
		return false
	}
	u, err := url.Parse(raw)
	if err != nil || len(raw) > maxPushEndpoint || u.Scheme != "https" || u.User != nil || (u.Port() != "" && u.Port() != "443") {
		return false
	}
	host := strings.ToLower(u.Hostname())
	for _, exact := range []string{"web.push.apple.com", "fcm.googleapis.com", "updates.push.services.mozilla.com"} {
		if host == exact {
			return true
		}
	}
	for _, suffix := range []string{".push.apple.com", ".push.services.mozilla.com", ".notify.windows.com"} {
		if sub, ok := strings.CutSuffix(host, suffix); ok && sub != "" {
			return true
		}
	}
	return false
}

func watch(status func() (*ipnstate.Status, error), login func(), secure func() bool) {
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
		message := describe(current)
		if message["https"] != "" && !secure() {
			delete(message, "https")
		}
		encoded, _ := json.Marshal(message)
		if string(encoded) != last {
			emit(message)
			last = string(encoded)
		}
	}
}

func describe(status *ipnstate.Status) map[string]string {
	if status.BackendState == "Running" {
		for _, address := range status.TailscaleIPs {
			if address.Is4() {
				message := map[string]string{"ready": address.String()}
				if len(status.CertDomains) > 0 {
					message["https"] = status.CertDomains[0]
				}
				return message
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
	if secured, ok := phone.(*tls.Conn); ok && secured.Handshake() != nil {
		return
	}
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
