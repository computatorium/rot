#!/usr/bin/env bash
# GitHub's runner images ship toolchains Rot's builds never use.
set -u
df -h / | tail -1
sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/.ghcup \
  /opt/hostedtoolcache/CodeQL /usr/local/share/boost /usr/share/swift \
  /usr/local/share/powershell /usr/local/lib/node_modules /opt/az 2>/dev/null || true
sudo docker image prune --all --force >/dev/null 2>&1 || true
df -h / | tail -1
