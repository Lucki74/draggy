#!/bin/sh
# Stands in for gopls in src/starting.rs. It notes its start, takes as long as the project's `start` file sleeps, answers
# `initialize`, and then finds an error in every Go file.
echo started >> starts
. ./start
say() { printf 'Content-Length: %d\r\n\r\n%s' "${#1}" "$1"; }
say '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}'
while sleep 0.5; do
  for file in "$PWD"/*.go; do
    say '{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file://'"$file"'","diagnostics":[{"range":{"start":{"line":0,"character":0}},"severity":1,"message":"undefined: x"}]}}'
  done
done
