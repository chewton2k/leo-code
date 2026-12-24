package main

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"os"
	"strings"
	"time"

	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tsnet"
)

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
	go func() {
		_, _ = io.Copy(io.Discard, input)
		os.Exit(0)
	}()
	quiet := func(string, ...any) {}
	server := &tsnet.Server{Dir: state, Hostname: name, Logf: quiet, UserLogf: quiet}
	listener, err := server.Listen("tcp", ":"+port)
	check(err)
	client, err := server.LocalClient()
	check(err)
	go watch(
		func() (*ipnstate.Status, error) { return client.StatusWithoutPeers(context.Background()) },
		func() { _ = client.StartLoginInteractive(context.Background()) },
	)
	slots := make(chan struct{}, 32)
	for {
		phone, err := listener.Accept()
		check(err)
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

func say(key, value string) {
	_ = json.NewEncoder(os.Stdout).Encode(map[string]string{key: value})
}

func check(err error) {
	if err != nil {
		say("error", err.Error())
		os.Exit(1)
	}
}

func watch(status func() (*ipnstate.Status, error), login func()) {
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
		if key, value := describe(current); key+value != last {
			say(key, value)
			last = key + value
		}
	}
}

func describe(status *ipnstate.Status) (string, string) {
	if status.BackendState == "Running" {
		for _, address := range status.TailscaleIPs {
			if address.Is4() {
				return "ready", address.String()
			}
		}
	}
	if status.BackendState == "NeedsMachineAuth" {
		return "wait", "Approve this device in the Tailscale admin console"
	}
	if status.AuthURL != "" {
		return "login", status.AuthURL
	}
	return "wait", "Connecting to your tailnet"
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
