#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../tailnet"
mkdir -p ../target
CGO_ENABLED=0 GOOS=darwin GOARCH=arm64 go build -trimpath -ldflags='-s -w' -o ../target/leo-tailnet .
install -m 644 "$(go list -m -f '{{.Dir}}' tailscale.com)/LICENSE" ../target/leo-tailnet.LICENSE
