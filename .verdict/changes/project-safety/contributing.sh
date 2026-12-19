#!/bin/sh
# Check the two places where a contributor prepares and reports the work.
set -eu
cd "$(dirname "$0")/../../.."
for file in CONTRIBUTING.md .github/pull_request_template.md; do
    for pattern in 'contract author|author of the contract' 'implementer|worker' 'different|separate|independent' 'verdict freeze' 'verdict run'; do
        grep -Eiq "$pattern" "$file" || { echo "$file is missing $pattern" >&2; exit 1; }
    done
done
echo PASS
