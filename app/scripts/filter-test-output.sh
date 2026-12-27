#!/bin/bash
# PreToolUse hook: for test commands, keep the full log on disk and print only failure lines.
input=$(cat)
cmd=$(echo "$input" | jq -r '.tool_input.command')
# Only plain test commands: a compound command would make exit= report the last command, not the test.
# Matches are auto-approved, so arguments allow no newline, substitution or redirect.
plain_args="[[:alnum:][:blank:]\"'_./:=@,+-]*"
if [[ "$cmd" =~ ^(npm test|npm run test|npm run check)([[:blank:]]+$plain_args)?$ ]]; then
  # One log for each run: sessions side by side would read each other's results.
  log="${TMPDIR:-/tmp}/draggy-test-$$.log"
  filtered="{ $cmd; } > '$log' 2>&1; rc=\$?; grep -A 5 -E '(^ *(FAIL|×|✗)|AssertionError|Test Files|Tests  |Type error|not found|ERR!|Cannot find)' '$log' | head -100; echo \"exit=\$rc (full log: $log)\"; exit \$rc"
  echo "$input" | jq --arg f "$filtered" \
    '{hookSpecificOutput:{hookEventName:"PreToolUse",permissionDecision:"allow",updatedInput:(.tool_input+{command:$f})}}'
else
  echo "{}"
fi
