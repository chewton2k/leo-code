package main

import (
	"bufio"
	"context"
	"crypto/subtle"
	"crypto/tls"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"net/url"
	"os"
	"sort"
	"strconv"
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
	maxDialLine     = 512
	maxPeers        = 256
	maxMachineID    = 128
	leoPort         = "47433"
	dialTimeout     = 10 * time.Second
	dialRelayLimit  = 30 * time.Second
	whoisTimeout    = 5 * time.Second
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

type peerEntry struct {
	Name   string `json:"name"`
	Online bool   `json:"online"`
}

// Each previewed app gets its own port, so the phone's browser keeps the apps apart. Matches SLOTS in Leo.
const previewPorts = 32

func main() {
	if len(os.Args) != 6 {
		fmt.Fprintln(os.Stderr, "usage: leo-tailnet STATE_DIR HOSTNAME PORT LEO_ADDRESS PREVIEW_ADDRESS")
		os.Exit(2)
	}
	state, name, port, leo, preview := os.Args[1], os.Args[2], os.Args[3], os.Args[4], os.Args[5]
	input := bufio.NewReader(os.Stdin)
	line, err := input.ReadString('\n')
	check(err)
	secret := strings.TrimSpace(line)
	if secret == "" {
		check(fmt.Errorf("missing relay secret"))
	}
	go readCommands(input, pushHTTP)
	quiet := func(string, ...any) {}
	server := &tsnet.Server{Dir: state, Hostname: name, Logf: quiet, UserLogf: quiet}
	listener, err := server.Listen("tcp", ":"+port)
	check(err)
	client, err := server.LocalClient()
	check(err)
	dialListener, err := net.Listen("tcp", "127.0.0.1:0")
	check(err)
	say("dial", dialListener.Addr().String())
	go serveDial(
		dialListener,
		secret,
		func(ctx context.Context) (*ipnstate.Status, error) { return client.Status(ctx) },
		func(ctx context.Context, addr string) (net.Conn, error) { return server.Dial(ctx, "tcp", addr) },
	)
	whois := func(ctx context.Context, addr string) string {
		resp, err := client.WhoIs(ctx, addr)
		if err != nil || resp == nil || resp.Node == nil {
			return "-"
		}
		return sanitizeMachineID(string(resp.Node.StableID))
	}
	slots := make(chan struct{}, 32)
	// A dev server's live reload stays open for hours; Leo ends a preview connection itself.
	previewSlots := make(chan struct{}, 64)
	number, err := strconv.Atoi(port)
	check(err)
	// Without this port there is no app preview; the rest of phone access still works.
	for i := range previewPorts {
		if shown, err := server.Listen("tcp", ":"+strconv.Itoa(number+1+i)); err == nil {
			go func() { _ = serve(shown, preview, secret, whois, previewSlots, 0) }()
		}
	}
	secured := false
	secure := func() bool {
		if !secured {
			encrypted, err := server.ListenTLS("tcp", ":443")
			if err != nil {
				return false
			}
			secured = true
			go func() { _ = serve(encrypted, leo, secret, whois, slots, time.Minute) }()
			for i := range previewPorts {
				if shown, err := server.ListenTLS("tcp", ":"+strconv.Itoa(8443+i)); err == nil {
					go func() { _ = serve(shown, preview, secret, whois, previewSlots, 0) }()
				}
			}
		}
		return true
	}
	go watch(
		func() (*ipnstate.Status, error) { return client.StatusWithoutPeers(context.Background()) },
		func() { _ = client.StartLoginInteractive(context.Background()) },
		secure,
	)
	check(serve(listener, leo, secret, whois, slots, time.Minute))
}

func serve(listener net.Listener, leo, secret string, whois func(context.Context, string) string, slots chan struct{}, limit time.Duration) error {
	for {
		phone, err := listener.Accept()
		if err != nil {
			return err
		}
		select {
		case slots <- struct{}{}:
			go func() {
				relay(phone, leo, secret, whois, limit)
				<-slots
			}()
		default:
			_ = phone.Close()
		}
	}
}

func sanitizeMachineID(raw string) string {
	if raw == "" || len(raw) > maxMachineID {
		return "-"
	}
	for i := 0; i < len(raw); i++ {
		c := raw[i]
		if !((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-') {
			return "-"
		}
	}
	return raw
}

func serveDial(
	listener net.Listener,
	secret string,
	status func(context.Context) (*ipnstate.Status, error),
	dial func(context.Context, string) (net.Conn, error),
) {
	slots := make(chan struct{}, 16)
	for {
		conn, err := listener.Accept()
		if err != nil {
			return
		}
		select {
		case slots <- struct{}{}:
			go func() {
				handleDial(conn, secret, status, dial)
				<-slots
			}()
		default:
			_ = conn.Close()
		}
	}
}

func readLineLimit(r io.Reader, limit int) (string, bool) {
	var buf []byte
	var b [1]byte
	for len(buf) < limit {
		n, err := r.Read(b[:])
		if n > 0 {
			if b[0] == '\n' {
				return strings.TrimRight(string(buf), "\r"), true
			}
			buf = append(buf, b[0])
		}
		if err != nil {
			return "", false
		}
	}
	return "", false
}

func secretMatches(given, expected string) bool {
	return expected != "" && subtle.ConstantTimeCompare([]byte(given), []byte(expected)) == 1
}

func handleDial(
	conn net.Conn,
	secret string,
	status func(context.Context) (*ipnstate.Status, error),
	dial func(context.Context, string) (net.Conn, error),
) {
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(dialTimeout))
	line, ok := readLineLimit(conn, maxDialLine)
	if !ok {
		return
	}
	given, rest, found := strings.Cut(line, " ")
	if !found || !secretMatches(given, secret) {
		return
	}
	cmd, arg, hasArg := strings.Cut(rest, " ")
	switch cmd {
	case "PEERS":
		if hasArg {
			_, _ = io.WriteString(conn, "ERR bad_request\n")
			return
		}
		ctx, cancel := context.WithTimeout(context.Background(), whoisTimeout)
		st, err := status(ctx)
		cancel()
		if err != nil || st == nil {
			_, _ = io.WriteString(conn, "ERR offline\n")
			return
		}
		peers := listLeoPeers(st)
		encoded, err := json.Marshal(peers)
		if err != nil {
			_, _ = io.WriteString(conn, "ERR failed\n")
			return
		}
		_, _ = io.WriteString(conn, "OK\n")
		_, _ = conn.Write(append(encoded, '\n'))
	case "DIAL":
		if !hasArg || arg == "" {
			_, _ = io.WriteString(conn, "ERR bad_request\n")
			return
		}
		ctx, cancel := context.WithTimeout(context.Background(), dialTimeout)
		defer cancel()
		st, err := status(ctx)
		if err != nil || st == nil {
			_, _ = io.WriteString(conn, "ERR offline\n")
			return
		}
		target, err := resolvePeerDial(st, arg)
		if err != nil {
			_, _ = io.WriteString(conn, "ERR forbidden\n")
			return
		}
		remote, err := dial(ctx, target)
		if err != nil {
			_, _ = io.WriteString(conn, "ERR offline\n")
			return
		}
		defer remote.Close()
		_ = conn.SetDeadline(time.Now().Add(dialRelayLimit))
		_ = remote.SetDeadline(time.Now().Add(dialRelayLimit))
		if _, err := io.WriteString(conn, "OK\n"); err != nil {
			return
		}
		go func() {
			_, _ = io.Copy(remote, conn)
			if half, ok := remote.(*net.TCPConn); ok {
				_ = half.CloseWrite()
			}
		}()
		_, _ = io.Copy(conn, remote)
	default:
		_, _ = io.WriteString(conn, "ERR bad_request\n")
	}
}

func ownName(st *ipnstate.Status, ps *ipnstate.PeerStatus) string {
	if st.Self == nil {
		return ""
	}
	_, ours, _ := strings.Cut(strings.TrimSuffix(strings.ToLower(st.Self.DNSName), "."), ".")
	short, suffix, _ := strings.Cut(strings.TrimSuffix(strings.ToLower(ps.DNSName), "."), ".")
	if ours == "" || suffix != ours {
		return ""
	}
	return short
}

func listLeoPeers(st *ipnstate.Status) []peerEntry {
	var out []peerEntry
	seen := make(map[string]struct{})
	for _, ps := range st.Peer {
		if ps == nil || (st.Self != nil && ps.ID != "" && ps.ID == st.Self.ID) {
			continue
		}
		name := ownName(st, ps)
		if !strings.HasPrefix(name, "leo-") {
			continue
		}
		if _, dup := seen[name]; dup {
			continue
		}
		seen[name] = struct{}{}
		out = append(out, peerEntry{Name: name, Online: ps.Online})
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	if len(out) > maxPeers {
		out = out[:maxPeers]
	}
	if out == nil {
		return []peerEntry{}
	}
	return out
}

func isTailnetIP(ip netip.Addr) bool {
	if ip.Is4() {
		b := ip.As4()
		return b[0] == 100 && b[1] >= 64 && b[1] < 128
	}
	if ip.Is6() {
		return netip.MustParsePrefix("fd7a:115c:a1e0::/48").Contains(ip)
	}
	return false
}

func resolvePeerDial(st *ipnstate.Status, raw string) (string, error) {
	if raw == "" || strings.IndexFunc(raw, func(r rune) bool { return r <= ' ' || r >= 0x7f }) >= 0 {
		return "", fmt.Errorf("invalid target")
	}
	host := raw
	if h, port, err := net.SplitHostPort(raw); err == nil {
		if port != leoPort {
			return "", fmt.Errorf("forbidden port")
		}
		host = h
	} else if strings.Contains(raw, ":") && !isRawIPv6(raw) {
		return "", fmt.Errorf("invalid target")
	}
	host = strings.TrimSuffix(strings.ToLower(host), ".")
	if host == "" || host == "localhost" {
		return "", fmt.Errorf("invalid host")
	}
	wantIP, err := netip.ParseAddr(host)
	isIP := err == nil
	if isIP && !isTailnetIP(wantIP) {
		return "", fmt.Errorf("non-tailnet address")
	}
	for _, ps := range st.Peer {
		if ps == nil || (st.Self != nil && ps.ID != "" && ps.ID == st.Self.ID) {
			continue
		}
		matched := false
		if isIP {
			for _, ip := range ps.TailscaleIPs {
				if ip == wantIP {
					matched = true
					break
				}
			}
		} else {
			dns := strings.TrimSuffix(strings.ToLower(ps.DNSName), ".")
			if dns != "" && (host == dns || host == ownName(st, ps)) {
				matched = true
			}
		}
		if !matched {
			continue
		}
		for _, ip := range ps.TailscaleIPs {
			if ip.Is4() && isTailnetIP(ip) {
				return net.JoinHostPort(ip.String(), leoPort), nil
			}
		}
		return "", fmt.Errorf("peer has no tailnet address")
	}
	return "", fmt.Errorf("unknown peer")
}

func isRawIPv6(raw string) bool {
	ip, err := netip.ParseAddr(raw)
	return err == nil && ip.Is6()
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

func relay(phone net.Conn, leo, secret string, whois func(context.Context, string) string, limit time.Duration) {
	defer phone.Close()
	_ = phone.SetDeadline(time.Now().Add(time.Minute))
	if secured, ok := phone.(*tls.Conn); ok && secured.Handshake() != nil {
		return
	}
	if limit == 0 {
		_ = phone.SetDeadline(time.Time{})
	}
	remoteAddr := phone.RemoteAddr().String()
	peer, _, err := net.SplitHostPort(remoteAddr)
	if err != nil {
		return
	}
	machineID := "-"
	if whois != nil {
		ctx, cancel := context.WithTimeout(context.Background(), whoisTimeout)
		machineID = sanitizeMachineID(whois(ctx, remoteAddr))
		cancel()
	}
	local, err := net.DialTimeout("tcp", leo, 5*time.Second)
	if err != nil {
		return
	}
	defer local.Close()
	if _, err := fmt.Fprintf(local, "%s %s %s\n", secret, peer, machineID); err != nil {
		return
	}
	go func() {
		_, _ = io.Copy(local, phone)
		if half, ok := local.(*net.TCPConn); ok {
			_ = half.CloseWrite()
		}
	}()
	var out io.Writer = phone
	if limit == 0 {
		out = unstalled{phone}
	}
	_, _ = io.Copy(out, local)
}

// unstalled gives up on a phone that stops reading, so it cannot hold a preview slot for good.
type unstalled struct{ net.Conn }

func (c unstalled) Write(data []byte) (int, error) {
	_ = c.SetWriteDeadline(time.Now().Add(2 * time.Minute))
	return c.Conn.Write(data)
}
