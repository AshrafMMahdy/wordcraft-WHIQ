#!/usr/bin/env bash
# WHIQ MCP smoke test: runs the headless binary end to end over stdio, the way the platform's
# supervisor does (one process, read/write roots set to a scratch folder, author set), and checks
# every answer. Usage:
#   tests/mcp-contract/smoke.sh [path/to/wordcraft-cli]
# Default binary: target/release/wordcraft-cli (build it with `cargo build --release -p wordcraft-cli`;
# set CRAFT_FONTS_DIR to a craft-fonts checkout so the Arabic fallback face is embedded).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
bin="${1:-${CARGO_TARGET_DIR:-$repo/target}/release/wordcraft-cli}"
[ -x "$bin" ] || { echo "no binary at $bin (cargo build --release -p wordcraft-cli)"; exit 2; }
bin="$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")"   # the server is exec'd after a cd into the scratch folder, so a relative path must be made absolute first
work="$(mktemp -d "${TMPDIR:-/tmp}/whiq-smoke.XXXXXX")"
trap 'rm -rf "$work"' EXIT
fail=0
printf '# One\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n> A quote.\n' > "$work/smoke.md"
coproc MCP { cd "$work" && exec "$bin" mcp --automation-read-root "$work" --automation-write-root "$work" --author "Smoke Agent" 2>"$work/stderr.log"; }
id=0
# send METHOD PARAMS-JSON -> prints the reply line
send() {
  id=$((id + 1))
  printf '{"jsonrpc":"2.0","id":%d,"method":"%s","params":%s}\n' "$id" "$1" "$2" >&"${MCP[1]}"
  local line
  IFS= read -r -t 60 line <&"${MCP[0]}" || { echo "FAIL: no answer to $1 within 60 s"; fail=1; return; }
  printf '%s' "$line"
}
# check NAME ARGS-JSON EXPECT-REGEX: a tools/call whose answer must match
check() {
  local out
  out="$(send tools/call "{\"name\":\"$1\",\"arguments\":$2}")"
  if [[ "$out" =~ $3 ]] && [[ "$out" == *structuredContent* ]]; then
    echo "ok   $1"
  else
    echo "FAIL $1 $2"; echo "     ${out:0:400}"; fail=1
  fi
}
out="$(send initialize '{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}')"
[[ "$out" == *'"name":"wordcraft"'* ]] && echo "ok   initialize" || { echo "FAIL initialize: $out"; fail=1; }
printf '{"jsonrpc":"2.0","method":"notifications/initialized"}\n' >&"${MCP[1]}"
out="$(send tools/list '{}')"
[[ "$out" == *'"readOnlyHint":true'* && "$out" == *'"destructiveHint":true'* && "$out" == *server_status* ]] && echo "ok   tools/list" || { echo "FAIL tools/list"; fail=1; }
check new '{}' '"isError":false'
check execute '{"command":"text.insert","params":{"text":"Quarterly report\nمرحبا بالعالم\nSales grew.","paragraphs":true}}' '"isError":false'
check save '{"path":"report.docx"}' '"saved":true'
check save '{"path":"report.docx"}' 'OLD_report.docx'
# (item 64's review: another case is not selected unasked; matchCase: false asks for it and the answer says how it matched)
check execute '{"command":"select.text","params":{"text":"sales grew","matchCase":false}}' '"kind":"case"'
check execute '{"command":"FORMAT_BOLD"}' '"code":"not_found".*format\.bold'
check execute '{"command":"format.blod"}' '"code":"not_found"'
check save '{"path":"../escape.docx"}' '"code":"outside_root"'
check render '{"page":1,"dpi":48}' '"type":"image"'
check save '{"path":"report.pdf","markup":true}' '"isError":false'
check inspect '{}' '"isError":false'
check batch '{"caller":"Smoke Reviewer","commands":[{"command":"review.trackChanges","params":{"value":true}},{"command":"select.text","params":{"text":"Sales grew"}},{"command":"text.insert","params":{"text":"Sales rose"}},{"command":"select.text","params":{"text":"Quarterly"}},{"command":"review.newComment","params":{"text":"Check the title"}}]}' '"ran":5'
check execute '{"command":"review.changeReport","params":{}}' '"author":"Smoke Reviewer"'
check execute '{"command":"review.resolve","params":{"accept":true,"author":"Smoke Reviewer"}}' '"resolved":\['
check open '{"path":"report.docx"}' '"document":"doc-[0-9]+"'
check open '{"path":"smoke.md"}' '"isError":false'
check execute '{"command":"caret.docEnd"}' '"isError":false'
check execute '{"command":"insert.pageBreak"}' '"isError":false'
check execute '{"command":"text.insert","params":{"text":"Two"}}' '"isError":false'
check render '{"pages":"1-2","dpi":36}' '"total_pages"'
check save '{"path":"markdown.docx"}' '"saved":true'
check server_status '{}' '"faces":[1-9][0-9]*,"families":\["'
check server_status '{}' '"measured":true'
check job_status '{}' '"jobs":\[\]'
check job_status '{"job_id":"job-1"}' '"code":"not_found"'
check cancel '{}' '"status":"not_running"'
check evict '{}' '"evicted":\[\{'
check inspect '{}' '"code":"evicted"'
exec {MCP[1]}>&-
wait "$MCP_PID" || { echo "FAIL server exit status $?"; fail=1; }
for f in report.docx OLD_report.docx report.pdf; do
  [ -s "$work/$f" ] && echo "ok   file $f" || { echo "FAIL missing $f"; fail=1; }
done
[ "$fail" = 0 ] && echo "SMOKE OK" || { echo "SMOKE FAILED"; cat "$work/stderr.log"; }
exit "$fail"
